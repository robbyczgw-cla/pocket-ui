//! The Lens builder of the web companion (`page/lens.js`): `/api/lens*`.
//!
//! **One state for every answer.** [`CuratorShare`] holds Curator's index and the smart shelves as the UI thread last had
//! them. Only the UI thread writes it ([`Desk::publish`]); a worker clones what it needs and counts without the lock.
//! Every answer names the generation it was counted for, and a save for another one is refused.
//!
//! **One press, one effect.** A save carries a random mark (`once`). The UI thread takes saves and questions about them one
//! after the other ([`Desk::answer`]) and uses a mark up with the first answer, a refusal too: a request that comes twice
//! or late never writes a second time.
//!
//! **Shelves by reference.** `<run>.<id>.<rev>`: this start of pocket-ui, the shelf, and how often it changed. A link to a
//! shelf that changed or went is refused, never applied to another one.

use std::collections::{HashSet, VecDeque};
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::api::{self, Ctx};
use super::http::{self, Request, Response};
use super::{Edit, Shared};
use crate::curator::lens::shelf_shown_name;
use crate::curator::prefs::{shelves_moved, Prefs, SmartShelf, SHELF_NAME_MAX};
use crate::curator::sort::Order;
use crate::curator::{Facet, Index, Lens, Mark, Marks};
use crate::i18n;

/// Characters and bytes a filter's key may have.
const KEY_MAX: usize = 80;
const KEY_BYTES: usize = 320;
/// Filters of one shelf. One that has more already (from a sync) keeps them and can still be changed.
const MARKS_MAX: usize = 256;
/// Smart shelves up to which the browser makes new ones.
const SHELVES_MAX: usize = 50;
/// Games in one answer.
const PAGE: usize = 60;
/// Answers kept whole, and used marks kept in all before a new run starts.
const ANSWERS: usize = 16;
const USED_MAX: usize = 4096;

// --- the state the UI thread shares -----------------------------------------------------------------------------------

/// Whether the builder can count and save now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Ready,
    /// No index yet. `waiting`: a new game list goes in only once the player is on Home.
    Indexing { waiting: bool },
    /// A game runs or is about to start.
    Playing,
    /// The settings are being put back from a backup.
    Restoring,
}

impl Default for State {
    /// Before the UI thread published anything.
    fn default() -> State {
        State::Indexing { waiting: false }
    }
}

/// A smart shelf as it was last published.
#[derive(Clone, Debug)]
pub struct WebShelf {
    id: u64,
    rev: u64,
    pub shelf: SmartShelf,
}

/// Curator as the companion sees it, in memory only.
#[derive(Clone, Default)]
pub struct CuratorShare {
    run: String,
    gen: u64,
    state: State,
    pub index: Option<Arc<Index>>,
    pub merge: bool,
    lens_on: bool,
    shelves_rev: u64,
    pub shelves: Arc<[WebShelf]>,
}

impl CuratorShare {
    fn gen(&self) -> String {
        format!("{}-{}", self.run, self.gen)
    }

    fn shelves_rev(&self) -> String {
        format!("{}-{}", self.run, self.shelves_rev)
    }

    fn reference(&self, s: &WebShelf) -> String {
        format!("{}.{}.{}", self.run, s.id, s.rev)
    }

    /// The place of the shelf `reference` means, if it is still as it was then.
    fn find(&self, reference: &str) -> Result<usize, Refusal> {
        let mut parts = reference.split('.');
        let (Some(run), Some(id), Some(rev), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else { return Err(Refusal::Reload) };
        let (Ok(id), Ok(rev)) = (id.parse::<u64>(), rev.parse::<u64>()) else { return Err(Refusal::Reload) };
        if run != self.run {
            return Err(Refusal::Reload);
        }
        let at = self.shelves.iter().position(|s| s.id == id).ok_or(Refusal::Gone)?;
        if self.shelves[at].rev == rev { Ok(at) } else { Err(Refusal::Changed) }
    }

    /// The index, when the builder may count with it.
    fn ready(&self) -> Result<&Arc<Index>, Refusal> {
        match self.state {
            State::Ready => self.index.as_ref().ok_or(Refusal::Indexing { waiting: false }),
            State::Indexing { waiting } => Err(Refusal::Indexing { waiting }),
            State::Playing => Err(Refusal::Playing),
            State::Restoring => Err(Refusal::Restoring),
        }
    }

    /// For `GET /api/status`.
    pub(super) fn status(&self) -> Value {
        let (state, waiting) = match self.state {
            State::Ready => ("ready", false),
            State::Indexing { waiting } => ("indexing", waiting),
            State::Playing => ("playing", false),
            State::Restoring => ("restoring", false),
        };
        json!(StatusOut { gen: self.gen(), state, waiting, shelves_rev: self.shelves_rev() })
    }

    /// The smart shelves for `GET /api/library`.
    pub(super) fn list(&self) -> Vec<Value> {
        let row = |(i, s): (usize, &WebShelf)| {
            json!(ShelfOut { index: Some(i), ..ShelfOut::of(self, s) })
        };
        self.shelves.iter().enumerate().map(row).collect()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StatusOut {
    gen: String,
    state: &'static str,
    waiting: bool,
    shelves_rev: String,
}

/// A shelf as the page gets it: its place in the library's list, or its filters in the builder.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ShelfOut<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    index: Option<usize>,
    r#ref: String,
    name: &'a str,
    shown_name: String,
    order: Order,
    pinned: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    marks: Option<Vec<Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    missing: Option<Vec<Value>>,
}

impl<'a> ShelfOut<'a> {
    fn of(share: &CuratorShare, s: &'a WebShelf) -> ShelfOut<'a> {
        let shown_name = shown_name(&s.shelf, share.index.as_deref()).to_string();
        ShelfOut { index: None, r#ref: share.reference(s), name: &s.shelf.name, shown_name, order: s.shelf.order, pinned: s.shelf.pinned, marks: None, missing: None }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Vocabulary<'a> {
    gen: String,
    shelves_rev: String,
    lens_on: bool,
    merge: bool,
    shelf_count: usize,
    library_total: usize,
    limits: Limits,
    orders: Vec<Value>,
    facets: Vec<Value>,
    shelf: Option<ShelfOut<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Limits {
    name: usize,
    key: usize,
    key_bytes: usize,
    marks: usize,
    shelves: usize,
    page: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Counted<'a> {
    gen: &'a str,
    facet: Option<&'a str>,
    total: u32,
    suggested_name: String,
    facets: Vec<Value>,
    order: Vec<&'a str>,
    live: usize,
    counts: Vec<u32>,
    taken: Vec<u32>,
}

/// At most one count and one save at a time, so that workers are left for everything else.
#[derive(Default)]
pub(crate) struct Turns {
    count: Mutex<()>,
    save: Mutex<()>,
}

fn turn(m: &Mutex<()>) -> Result<MutexGuard<'_, ()>, Refusal> {
    match m.try_lock() {
        Ok(turn) => Ok(turn),
        Err(TryLockError::Poisoned(e)) => Ok(e.into_inner()),
        Err(TryLockError::WouldBlock) => Err(Refusal::Busy),
    }
}

// --- refusals ---------------------------------------------------------------------------------------------------------

/// Why the Pocket did not do it. The page goes by the code (`page/lens.js`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Invalid,
    Reload,
    Gen,
    Gone,
    Changed,
    NameTaken,
    Full,
    LensOff,
    Spent,
    Card,
    Busy,
    Indexing { waiting: bool },
    Playing,
    Restoring,
}

impl Refusal {
    fn says(self) -> (u16, &'static str, &'static str) {
        match self {
            Refusal::Invalid => (400, "invalid", "The Pocket did not accept this shelf. Check its name and filters."),
            Refusal::Reload => (409, "reload", "Reload this page, then save again."),
            Refusal::Gen => (409, "gen", "Your library changed. Check the result and save again."),
            Refusal::Gone => (409, "gone", "This shelf is no longer there."),
            Refusal::Changed => (409, "changed", "This shelf changed on the Pocket."),
            Refusal::NameTaken => (409, "name_taken", "Another shelf has this name. Choose a different one."),
            Refusal::Full => (409, "full", "The Pocket has no room for another smart shelf."),
            Refusal::LensOff => (409, "lens_off", "Lens is off on the Pocket. Saving turns it on, so the shelf shows on Home."),
            Refusal::Spent => (409, "spent", "Check your shelves, then save again if it's missing."),
            Refusal::Card => (500, "card", "The Pocket couldn't save it."),
            Refusal::Busy => (429, "busy", "The Pocket is busy. Try again in a moment."),
            Refusal::Indexing { .. } => (503, "indexing", "Curator is reading your library. This takes a moment."),
            Refusal::Playing => (503, "playing", "A game is running. Your filters stay here until it ends."),
            Refusal::Restoring => (503, "restoring", "The Pocket is restoring a backup. Your filters stay here until it is done."),
        }
    }

    pub fn code(self) -> &'static str {
        self.says().1
    }

    fn response(self) -> Response {
        let (status, code, error) = self.says();
        let mut body = json!({ "error": error, "code": code });
        match self {
            Refusal::Indexing { waiting } => body["waiting"] = json!(waiting),
            Refusal::Playing => body["playing"] = json!(true),
            _ => {}
        }
        let r = Response::json(status, &body);
        if matches!(status, 429 | 503) { r.with("Retry-After", "2") } else { r }
    }
}

impl From<Refusal> for Response {
    fn from(r: Refusal) -> Response {
        r.response()
    }
}

// --- the UI thread's side ---------------------------------------------------------------------------------------------

/// What the App has now, for [`Desk::publish`].
pub struct Now<'a> {
    pub index: Option<&'a Arc<Index>>,
    pub prefs: &'a Prefs,
    /// A game runs, starts or waits to start.
    pub playing: bool,
    /// A new game list waits to go in.
    pub waiting: bool,
    pub restoring: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Set {
    #[default]
    Off,
    Include,
    Exclude,
}

/// One filter as the page sends it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Filter {
    facet: String,
    key: String,
    mark: Set,
}

/// `POST /api/lens/shelf`. `set` is the difference to the shelf as it is; what a field leaves out stays.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Save {
    gen: String,
    once: String,
    new: Option<bool>,
    #[serde(rename = "ref")]
    reference: Option<String>,
    #[serde(default)]
    set: Vec<Filter>,
    name: Option<String>,
    order: Option<Order>,
    pinned: Option<bool>,
    #[serde(default)]
    turn_on_lens: bool,
}

/// `POST /api/lens/saved`: what became of a save.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    gen: String,
    once: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Question {
    Save(Box<Save>),
    Check(Check),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Saved { reference: String, gen: String },
    Refused(Refusal),
    /// The save never came, and will not be taken any more.
    NotSaved,
    /// Asked about a save from before pocket-ui started anew.
    Restarted,
}

/// A question to the UI thread, with the place for its answer (`Edit::Lens`).
#[derive(Clone)]
pub struct Ask {
    pub question: Question,
    answer: Arc<OnceLock<Outcome>>,
}

impl Ask {
    fn new(question: Question) -> Ask {
        Ask { question, answer: Arc::default() }
    }

    pub fn answer(&self, outcome: Outcome) {
        let _ = self.answer.set(outcome);
    }
}

impl std::fmt::Debug for Ask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.question.fmt(f)
    }
}

impl PartialEq for Ask {
    fn eq(&self, other: &Ask) -> bool {
        self.question == other.question
    }
}

/// A shelf that was just written: its place before (none: it is new) and now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Written {
    pub before: Option<usize>,
    pub now: usize,
}

/// What the UI thread keeps for the builder: the shelves' numbers and the marks of saves already answered.
pub struct Desk {
    run: String,
    next_id: u64,
    answers: VecDeque<(String, Outcome)>,
    used: HashSet<String>,
}

impl Default for Desk {
    fn default() -> Desk {
        Desk { run: new_run(), next_id: 1, answers: VecDeque::new(), used: HashSet::new() }
    }
}

fn new_run() -> String {
    super::random_bytes::<6>().map_or_else(|_| format!("{:x}", crate::recents::now_secs()), |b| super::hex(&b))
}

/// The same shelf to the player; how it is kept on the card (`SmartShelf::tags`) doesn't count.
fn same(a: &SmartShelf, b: &SmartShelf) -> bool {
    (&a.name, &a.lens, a.pinned, a.order) == (&b.name, &b.lens, b.pinned, b.order)
}

impl Desk {
    /// Stores what changed for the workers. Comparisons only when nothing did.
    pub fn publish(&mut self, shared: &Shared, now: &Now) {
        let share = &mut *shared.curator.lock().unwrap_or_else(|e| e.into_inner());
        // A bundle's restore replaces the files on a worker's thread.
        let restoring = now.restoring || matches!(shared.migration_restore_lock.try_lock(), Err(TryLockError::WouldBlock));
        let state = match () {
            _ if now.playing => State::Playing,
            _ if restoring => State::Restoring,
            _ if now.waiting || now.index.is_none() => State::Indexing { waiting: now.waiting },
            _ => State::Ready,
        };
        let waited = matches!(share.state, State::Indexing { waiting: true });
        let same_index = match (&share.index, now.index) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        if share.run != self.run || !same_index || share.merge != now.prefs.merge_versions || (now.waiting && !waited) {
            share.gen += 1;
        }
        if !same_index {
            share.index = now.index.cloned();
        }
        share.state = state;
        share.merge = now.prefs.merge_versions;
        self.publish_shelves(share, now.prefs, None);
    }

    /// The shelves with their numbers: one that is still there keeps its own and counts a change, any other gets a new
    /// one. `written`: a save knows which shelf it changed, also when its name and its filters are both new.
    fn publish_shelves(&mut self, share: &mut CuratorShare, prefs: &Prefs, written: Option<Written>) {
        let new_run = share.run != self.run;
        let unchanged = share.shelves.len() == prefs.shelves.len() && share.shelves.iter().zip(&prefs.shelves).all(|(a, b)| same(&a.shelf, b));
        if unchanged && !new_run && share.lens_on == prefs.lens {
            return;
        }
        share.run.clone_from(&self.run);
        share.lens_on = prefs.lens;
        share.shelves_rev += 1;
        let before: Vec<SmartShelf> = share.shelves.iter().map(|s| s.shelf.clone()).collect();
        let mut from: Vec<Option<usize>> = vec![None; prefs.shelves.len()];
        for (old, new) in shelves_moved(&before, &prefs.shelves).into_iter().enumerate() {
            if let Some(new) = new {
                from[new] = Some(old);
            }
        }
        if let Some(w) = written {
            from.iter_mut().filter(|f| f.is_some() && **f == w.before).for_each(|f| *f = None);
            from[w.now] = w.before;
        }
        let number = |(shelf, from): (&SmartShelf, Option<usize>)| {
            let (id, rev) = match from.map(|i| &share.shelves[i]) {
                Some(old) => (old.id, old.rev + u64::from(!same(&old.shelf, shelf))),
                None => {
                    self.next_id += 1;
                    (self.next_id - 1, 1)
                }
            };
            WebShelf { id, rev, shelf: shelf.clone() }
        };
        share.shelves = prefs.shelves.iter().zip(from).map(number).collect();
    }

    /// Answers a question about a save, or does it. [`publish`](Self::publish) comes right before. `Written` only when this very
    /// call wrote a shelf: the App shows it then.
    pub fn answer(&mut self, question: &Question, shared: &Shared, prefs: &mut Prefs, data_dir: &Path) -> (Outcome, Option<Written>) {
        let (gen, once) = match question {
            Question::Save(s) => (&s.gen, &s.once),
            Question::Check(c) => (&c.gen, &c.once),
        };
        let checking = matches!(question, Question::Check(_));
        if gen.split('-').next() != Some(self.run.as_str()) {
            return (if checking { Outcome::Restarted } else { Outcome::Refused(Refusal::Reload) }, None);
        }
        if let Some((_, known)) = self.answers.iter().find(|(o, _)| o == once) {
            return (known.clone(), None);
        }
        if !self.used.insert(once.clone()) {
            return (Outcome::Refused(Refusal::Spent), None);
        }
        let Question::Save(save) = question else { return (Outcome::NotSaved, None) };
        let (outcome, written) = match self.save(save, shared, prefs, data_dir) {
            Ok((reference, gen, written)) => (Outcome::Saved { reference, gen }, Some(written)),
            Err(why) => (Outcome::Refused(why), None),
        };
        self.answers.push_back((once.clone(), outcome.clone()));
        if self.answers.len() > ANSWERS {
            self.answers.pop_front();
        }
        if self.used.len() >= USED_MAX {
            // Every generation and reference of the old run is void with it, so no old request can write.
            (self.run, self.used) = (new_run(), HashSet::new());
            self.answers.clear();
        }
        (outcome, written)
    }

    fn save(&mut self, save: &Save, shared: &Shared, prefs: &mut Prefs, data_dir: &Path) -> Result<(String, String, Written), Refusal> {
        let share = shared.curator.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let ix = share.ready()?;
        if save.gen != share.gen() {
            return Err(Refusal::Gen);
        }
        let at = save.reference.as_deref().map(|r| share.find(r)).transpose()?;
        let was = at.map(|i| &prefs.shelves[i]);
        let lens = with_filters(was.map(|s| s.lens.clone()).unwrap_or_default(), ix, &save.set)?;
        let name = match (&save.name, was) {
            (Some(name), _) => stored_name(tidy_name(name)?, &lens, ix),
            (None, Some(shelf)) => shelf.name.clone(),
            (None, None) => return Err(Refusal::Invalid),
        };
        if prefs.shelf_name_taken(&name, at) {
            return Err(Refusal::NameTaken);
        }
        if at.is_none() && prefs.shelves.len() >= SHELVES_MAX {
            return Err(Refusal::Full);
        }
        if !prefs.lens && !save.turn_on_lens {
            return Err(Refusal::LensOff);
        }
        let change = |p: &mut Prefs| {
            p.lens = true;
            let i = at.unwrap_or_else(|| p.add_shelf(&name, Lens::default()));
            let shelf = &mut p.shelves[i];
            (shelf.lens, shelf.name) = (lens, name.clone());
            shelf.order = save.order.unwrap_or(shelf.order);
            shelf.pinned = save.pinned.unwrap_or(shelf.pinned);
            i
        };
        let i = prefs.edit(data_dir, change).map_err(|e| {
            eprintln!("web: can't save a smart shelf: {e}");
            Refusal::Card
        })?;
        // A save may put the shelves in another order; every name is a shelf's own.
        let now = prefs.shelves.iter().position(|s| s.name == name).unwrap_or(i);
        let written = Written { before: at, now };
        let share = &mut *shared.curator.lock().unwrap_or_else(|e| e.into_inner());
        self.publish_shelves(share, prefs, Some(written));
        Ok((share.reference(&share.shelves[now]), share.gen(), written))
    }
}

// --- filters and names ------------------------------------------------------------------------------------------------

/// `lens` with the page's changes. What the page doesn't name stays, also filters it can't show.
fn with_filters(mut lens: Lens, ix: &Index, set: &[Filter]) -> Result<Lens, Refusal> {
    let count = |lens: &Lens| Facet::ALL.iter().map(|&f| lens.keys(f).len() + lens.excluded_keys(f).len()).sum::<usize>();
    let max = MARKS_MAX.max(count(&lens));
    let shown = ix.shown_facets();
    let mut seen = HashSet::new();
    for f in set {
        let facet = Facet::from_id(&f.facet).filter(|facet| f.mark == Set::Off || shown.contains(facet)).ok_or(Refusal::Invalid)?;
        let chars = f.key.chars().count();
        if set.len() > MARKS_MAX || chars == 0 || chars > KEY_MAX || f.key.len() > KEY_BYTES || f.key.chars().any(char::is_control) {
            return Err(Refusal::Invalid);
        }
        let values = ix.facet(facet);
        // The same value twice, also by two of its keys: which one counts would be a guess.
        let known = values.position(&f.key);
        if !seen.insert((facet, known, known.is_none().then_some(&f.key))) {
            return Err(Refusal::Invalid);
        }
        let mark = match f.mark {
            Set::Off => Mark::Off,
            Set::Include => Mark::Included,
            Set::Exclude => Mark::Excluded,
        };
        lens.set(values, &f.key, mark);
    }
    if count(&lens) > max { Err(Refusal::Invalid) } else { Ok(lens) }
}

/// A name as the player typed it, with single spaces.
fn tidy_name(name: &str) -> Result<String, Refusal> {
    if name.chars().any(|c| c.is_control() || c == i18n::NAME_MARK) {
        return Err(Refusal::Invalid);
    }
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if (1..=SHELF_NAME_MAX).contains(&name.chars().count()) { Ok(name) } else { Err(Refusal::Invalid) }
}

/// A text of the Pocket in its language, without the marks only its painter needs.
fn shown(text: &str) -> String {
    i18n::tr(text).replace(i18n::NAME_MARK, "")
}

fn shown_name(shelf: &SmartShelf, ix: Option<&Index>) -> String {
    let suggested = ix.map(|ix| ix.suggest_name(&shelf.lens));
    shown(&shelf_shown_name(&shelf.name, &shelf.lens, suggested.as_deref()))
}

fn cut(name: &str) -> String {
    name.chars().take(SHELF_NAME_MAX).collect::<String>().trim_end().to_string()
}

/// The Lens's name for the filters in the Pocket's language, as long as a shelf's may be; "" when no known filter is marked,
/// so an empty shelf or one with only unknown filters is not called "All games".
fn suggestion(lens: &Lens, ix: &Index) -> String {
    let name = ix.suggest_name(lens);
    if lens.is_empty() || name == "All games" { String::new() } else { cut(&shown(&name)) }
}

/// The Lens's own name is kept in English, as the Pocket keeps it, so it follows the language (`shelf_shown_name`).
fn stored_name(name: String, lens: &Lens, ix: &Index) -> String {
    if name == suggestion(lens, ix) { cut(&ix.suggest_name(lens)) } else { name }
}

// --- the endpoints ----------------------------------------------------------------------------------------------------

/// A body with exactly the fields it may have, each once.
fn body<T: serde::de::DeserializeOwned>(req: &Request, body: &mut impl Read) -> Result<T, Response> {
    let bytes = http::read_body(body, req, http::MAX_JSON).map_err(|s| Response::error(s, if s == 413 { "That request is too large." } else { "The request was cut off." }))?;
    serde_json::from_slice(&bytes).map_err(|_| Refusal::Invalid.response())
}

fn share(ctx: &Ctx) -> CuratorShare {
    ctx.shared.curator.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// `GET /api/lens[?shelf=<ref>]`: every filter there is, in the Pocket's language, and the shelf's own.
pub fn vocabulary(ctx: &Ctx, req: &Request) -> Result<Response, Response> {
    let share = share(ctx);
    let ix = share.ready()?;
    let shelf = req.query("shelf").map(|r| share.find(r)).transpose()?.map(|at| &share.shelves[at]);
    let facets: Vec<Value> = ix
        .shown_facets()
        .into_iter()
        .map(|f| {
            let values: Vec<Value> = ix.facet(f).values.iter().map(|v| json!({ "key": v.key, "label": shown(&v.label) })).collect();
            json!({ "id": f.id(), "label": shown(f.label()), "values": values })
        })
        .collect();
    let shelf = shelf.map(|s| {
        let (marks, missing) = filters_of(&s.shelf.lens, ix);
        ShelfOut { marks: Some(marks), missing: Some(missing), ..ShelfOut::of(&share, s) }
    });
    Ok(Response::json(200, &json!(Vocabulary {
        gen: share.gen(),
        shelves_rev: share.shelves_rev(),
        lens_on: share.lens_on,
        merge: share.merge,
        shelf_count: share.shelves.len(),
        library_total: ix.catalog.len(),
        limits: Limits { name: SHELF_NAME_MAX, key: KEY_MAX, key_bytes: KEY_BYTES, marks: MARKS_MAX, shelves: SHELVES_MAX, page: PAGE },
        orders: Order::ALL.iter().map(|o| json!({ "id": o, "label": shown(o.label()) })).collect(),
        facets,
        shelf,
    })))
}

/// A shelf's filters: those the page has a value for, by that value's key, and the others as they are saved.
fn filters_of(lens: &Lens, ix: &Index) -> (Vec<Value>, Vec<Value>) {
    let shown = ix.shown_facets();
    let marks = Marks::of(lens, ix);
    let (mut here, mut missing) = (Vec::new(), Vec::new());
    for f in Facet::ALL {
        let values = ix.facet(f);
        let mut seen = HashSet::new();
        for (keys, mark, word) in [(lens.keys(f), Mark::Included, "include"), (lens.excluded_keys(f), Mark::Excluded, "exclude")] {
            for key in keys {
                match values.position(key).filter(|_| shown.contains(&f)) {
                    Some(at) if marks.mark(f, at) != mark || !seen.insert(at) => {}
                    Some(at) => here.push(json!({ "facet": f.id(), "key": values.values[at].key, "mark": word })),
                    None => missing.push(json!({ "facet": f.id(), "key": key, "mark": word })),
                }
            }
        }
    }
    (here, missing)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    gen: String,
    #[serde(rename = "ref")]
    reference: Option<String>,
    facet: Option<String>,
    set: Vec<Filter>,
    order: Option<Order>,
    offset: Option<usize>,
}

/// The state a query was asked for, and its filters: the shelf's with the page's changes.
fn asked(ctx: &Ctx, q: &Query) -> Result<(CuratorShare, Arc<Index>, Lens), Refusal> {
    let share = share(ctx);
    let ix = share.ready()?.clone();
    if q.gen != share.gen() {
        return Err(Refusal::Gen);
    }
    let lens = q.reference.as_deref().map(|r| share.find(r)).transpose()?.map(|at| share.shelves[at].shelf.lens.clone());
    let lens = with_filters(lens.unwrap_or_default(), &ix, &q.set)?;
    Ok((share, ix, lens))
}

/// `POST /api/lens/query`: how many games there are, and for the open group how many each value would leave.
pub fn query(ctx: &Ctx, req: &Request, input: &mut impl Read) -> Result<Response, Response> {
    let q: Query = body(req, input)?;
    if q.order.is_some() || q.offset.is_some() {
        return Err(Refusal::Invalid.into());
    }
    let _turn = turn(&ctx.shared.lens_turns.count)?;
    let (share, ix, lens) = asked(ctx, &q)?;
    let marks = Marks::of(&lens, &ix);
    let masks = ix.masks(&marks);
    let facets: Vec<Value> = ix.lens_facets(&lens, &masks.games).into_iter().map(|(f, live)| json!({ "id": f.id(), "live": live })).collect();
    let (mut order, mut live, mut counts, mut taken) = (Vec::new(), 0, Vec::new(), Vec::new());
    if let Some(id) = &q.facet {
        let f = Facet::from_id(id).filter(|f| ix.shown_facets().contains(f)).ok_or(Refusal::Invalid)?;
        let values = &ix.facet(f).values;
        let others = ix.matches_without(&lens, f, &masks.games);
        let all = ix.counts_among(f, &others, share.merge);
        let (rows, top) = ix.lens_values(f, &marks, &others);
        live = top;
        for at in rows {
            order.push(values[at].key.as_str());
            counts.push(all[at]);
            taken.push(if marks.mark(f, at) == Mark::Excluded { ix.comes_back(&masks, f, at, share.merge) } else { 0 });
        }
    }
    let (total, suggested_name) = (ix.count(&masks.games, share.merge), suggestion(&lens, &ix));
    Ok(Response::json(200, &json!(Counted { gen: &q.gen, facet: q.facet.as_deref(), total, suggested_name, facets, order, live, counts, taken })))
}

/// `POST /api/lens/games`: the games themselves, [`PAGE`] at a time, in the order asked for. The rows come from the index the
/// games were counted with, so the pages always add up to the total.
pub fn games(ctx: &Ctx, req: &Request, input: &mut impl Read) -> Result<Response, Response> {
    let q: Query = body(req, input)?;
    let (Some(order), Some(offset)) = (q.order, q.offset) else { return Err(Refusal::Invalid.into()) };
    let _turn = turn(&ctx.shared.lens_turns.count)?;
    let (share, ix, lens) = asked(ctx, &q)?;
    let list = ix.sorted(&ix.matches(&lens), share.merge, order);
    if offset > list.len() {
        return Err(Refusal::Invalid.into());
    }
    let player = api::player(&ctx.shared.data_dir);
    let row = |&g: &usize| {
        let game = ix.game(g);
        let system = ix.catalog.systems.iter().find(|s| s.id == game.system).map_or(game.system.as_str(), |s| s.name.as_str());
        api::row_of(ctx, &player, (&game.system, system), &game.path, &game.name)
    };
    let rows: Vec<Value> = list.iter().skip(offset).take(PAGE).map(row).collect();
    Ok(Response::json(200, &json!({ "gen": q.gen, "title": suggestion(&lens, &ix), "total": list.len(), "offset": offset, "games": rows })))
}

fn once_ok(once: &str) -> bool {
    once.len() == 32 && once.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Asks the UI thread. No answer in time: nothing is known, and the page asks again with the same mark.
fn ask(ctx: &Ctx, question: Question) -> Result<Outcome, Refusal> {
    let ask = Ask::new(question);
    ctx.shared.edit(Edit::Lens(ask.clone())).map_err(|_| Refusal::Busy)?;
    ask.answer.get().cloned().ok_or(Refusal::Busy)
}

/// `POST /api/lens/shelf`: makes a shelf (`new`) or changes one (`ref`), exactly one of them.
pub fn save(ctx: &Ctx, req: &Request, input: &mut impl Read) -> Result<Response, Response> {
    let save: Save = body(req, input)?;
    match (save.new, &save.reference) {
        (Some(true), None) | (None, Some(_)) => {}
        // An older page: never taken for a new shelf.
        (None, None) => return Err(Refusal::Reload.into()),
        _ => return Err(Refusal::Invalid.into()),
    }
    if !once_ok(&save.once) {
        return Err(Refusal::Invalid.into());
    }
    let _turn = turn(&ctx.shared.lens_turns.save)?;
    match ask(ctx, Question::Save(Box::new(save)))? {
        Outcome::Saved { reference, gen } => Ok(Response::json(200, &json!({ "ok": true, "ref": reference, "gen": gen }))),
        Outcome::Refused(why) => Err(why.into()),
        Outcome::NotSaved | Outcome::Restarted => Err(Refusal::Spent.into()),
    }
}

/// `POST /api/lens/saved`: what became of a save. Never writes one; a save that has not come by now is not taken any more.
pub fn saved(ctx: &Ctx, req: &Request, input: &mut impl Read) -> Result<Response, Response> {
    let check: Check = body(req, input)?;
    if !once_ok(&check.once) {
        return Err(Refusal::Invalid.into());
    }
    let state = match ask(ctx, Question::Check(check))? {
        Outcome::Saved { reference, gen } => json!({ "state": "saved", "ref": reference, "gen": gen }),
        Outcome::Refused(Refusal::Spent) => json!({ "state": "spent" }),
        Outcome::Refused(why) => json!({ "state": "refused", "code": why.code() }),
        Outcome::NotSaved => json!({ "state": "not_saved" }),
        Outcome::Restarted => json!({ "state": "restarted" }),
    };
    Ok(Response::json(200, &state))
}

#[cfg(test)]
#[path = "lens_tests.rs"]
mod tests;
