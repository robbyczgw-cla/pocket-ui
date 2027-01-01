// The Lens builder of the web companion: "#/lens" makes a smart shelf, "#/lens/<ref>" changes the filters of one.
// The Pocket counts and saves; this page keeps the draft. What it sends for a shelf that exists is only the difference
// to the shelf as it was shown, so filters this page cannot show are never lost.
//
// A save is sent once per press and never repeated. When its answer is missing or unclear, saving stays locked and only
// "Check again" asks what became of it, with the generation and the mark the save went out with. The draft and that
// pair are in sessionStorage before the save leaves, so a reload comes back to the same question.
//
// window.PocketLens: open(ref) shows the builder, status(lens, gameRunning) hands it the Pocket's state from
// /api/status, leave() ends it when another view opens, forget() drops every draft (signing out), and use(api) takes
// another way to ask the Pocket. `api(path, opts)` answers with the JSON or throws an Error with `status`, `code`,
// `waiting` and `retryAfter` as far as the Pocket sent them.
"use strict";

(function () {
  const PREFIX = "pocket-lens:";
  const RETRY = 2; // seconds
  const VALUES = 100; // rows of a filter group drawn at once
  const BODY = 65536; // bytes of a request

  const web = () => window.PocketWeb;
  const h = (...a) => web().h(...a);
  const t = (...a) => web().t(...a);

  let ask = (path, opts) => web().api(path, opts);
  let current = null;
  // Saves and checks on their way, by draft. They outlive the view: leaving it never frees the shelf for another save.
  const jobs = new Map();

  const send = (path, json, more) => ask(path, { method: "POST", json, ...more });
  const id = (facet, key) => facet + "\n" + key;
  const wide = () => window.matchMedia("(min-width: 1000px)").matches;
  const gamesText = (n) => (n === 1 ? t("1 game") : t("{n} games", { n }));

  // --- the draft in sessionStorage -----------------------------------------------------------------------------------

  const who = () => web().S.via + "|" + web().S.name;

  function readDraft(key) {
    try {
      const d = JSON.parse(sessionStorage.getItem(PREFIX + key));
      if (d && d.v === 1 && d.who === who()) return d;
      if (d) sessionStorage.removeItem(PREFIX + key);
    } catch (e) {
      // No storage, or not ours: no draft.
    }
    return null;
  }

  function writeDraft(key, d) {
    try {
      const text = JSON.stringify(d);
      sessionStorage.setItem(PREFIX + key, text);
      return sessionStorage.getItem(PREFIX + key) === text;
    } catch (e) {
      return false;
    }
  }

  function dropDraft(key) {
    try { sessionStorage.removeItem(PREFIX + key); } catch (e) { /* nothing kept */ }
  }

  function draftKeys() {
    const keys = [];
    try {
      for (let i = 0; i < sessionStorage.length; i++) {
        const k = sessionStorage.key(i);
        if (k.startsWith(PREFIX)) keys.push(k.slice(PREFIX.length));
      }
    } catch (e) {
      // No storage, no drafts.
    }
    return keys;
  }

  /// Another shelf's save whose outcome is still open.
  function openQuestion(key) {
    for (const k of draftKeys()) {
      const d = k === key ? null : readDraft(k);
      if (d && d.pending) return { href: k === "new" ? "#/lens" : "#/lens/" + encodeURIComponent(k), name: d.name };
    }
    return null;
  }

  function keep(b) {
    const d = {
      v: 1, who: who(), detached: b.detached, base: b.base, delta: [...b.delta.values()], name: b.name, touched: b.touched,
      order: b.order, pinned: b.pinned, turnOn: b.turnOn, pending: b.pending,
      labels: [...marks(b).values()].map((m) => [m.facet, m.key, labelOf(b, m.facet, m.key)]),
    };
    if (b.pending || dirty(b)) return writeDraft(b.key, d);
    dropDraft(b.key);
    return true;
  }

  // --- the draft's marks ---------------------------------------------------------------------------------------------

  const isNew = (b) => !b.ref || b.detached;

  /// Every filter as it stands: the shelf's own, then the draft's changes over them.
  function marks(b) {
    const all = new Map();
    if (b.base) for (const m of b.base.marks) all.set(id(m.facet, m.key), m);
    for (const [k, m] of b.delta) if (m.mark === "off") all.delete(k); else all.set(k, m);
    return all;
  }

  const markOf = (b, facet, key) => { const m = marks(b).get(id(facet, key)); return m ? m.mark : "off"; };

  function setMark(b, facet, key, mark) {
    const k = id(facet, key);
    const was = b.base && b.base.marks.find((m) => id(m.facet, m.key) === k);
    b.delta.delete(k);
    if (mark !== (was ? was.mark : "off")) b.delta.set(k, { facet, key, mark });
  }

  function dirty(b) {
    if (b.detached || b.delta.size || b.touched || b.turnOn) return true;
    const was = b.base || { order: "name", pinned: true };
    return b.order !== was.order || b.pinned !== was.pinned;
  }

  const set = (b) => [...b.delta.values()].map(({ facet, key, mark }) => ({ facet, key, mark }));
  const target = (b) => (isNew(b) ? {} : { ref: b.ref });
  const facetOf = (b, facet) => b.vocab && b.vocab.facets.find((f) => f.id === facet);

  function labelOf(b, facet, key) {
    const f = facetOf(b, facet);
    const v = f && f.values.find((x) => x.key === key);
    return v ? v.label : b.labels.get(id(facet, key)) || key;
  }

  // --- the view ------------------------------------------------------------------------------------------------------

  const alive = (b) => current === b && b.root.isConnected !== false;
  const locked = (b) => Boolean(b.pending || b.saving || b.wantSave || b.conflict);

  function open(ref) {
    ref = ref || null;
    const key = ref || "new";
    if (current && current.key === key && alive(current)) {
      if (current.hold) resume(current);
      return current.settled;
    }
    leave();
    const b = {
      key, ref, detached: false, base: null, delta: new Map(), labels: new Map(), name: "", touched: false, order: "name",
      pinned: true, turnOn: false, pending: null, saving: false, wantSave: false,
      vocab: null, facet: null, frozen: null, result: null, counted: false, version: 0, list: null,
      need: { library: false, vocab: true, query: true }, busy: null, timer: null, hold: false, blocked: null, conflict: null,
      note: null, misses: 0, names: null, drawn: VALUES, badName: false,
    };
    b.other = openQuestion(key);
    b.settled = new Promise((done) => { b.settle = done; });
    const d = readDraft(key);
    if (d) {
      b.detached = d.detached;
      b.base = d.base;
      for (const m of d.delta) b.delta.set(id(m.facet, m.key), m);
      for (const [facet, k, label] of d.labels) b.labels.set(id(facet, k), label);
      Object.assign(b, { name: d.name, touched: d.touched, order: d.order, pinned: d.pinned, turnOn: d.turnOn, pending: d.pending });
      b.saving = Boolean(b.pending) && jobs.has(key);
    }
    current = b;
    build(b);
    paint(b);
    pump(b);
    return b.settled;
  }

  function leave() {
    const b = current;
    if (!b) return;
    current = null;
    clearTimeout(b.timer);
    if (b.busy) b.busy.abort();
    const main = web().$("main");
    if (b.live) main.setAttribute("aria-live", b.live); else main.removeAttribute("aria-live");
    b.watch.disconnect();
    document.documentElement.classList.remove("lens-on");
    b.settle();
  }

  function forget() {
    leave();
    for (const k of draftKeys()) dropDraft(k);
  }

  // --- reading: one request at a time, the newest need next ----------------------------------------------------------

  function pump(b) {
    if (!alive(b) || b.busy) return;
    if (b.timer || b.hold || b.pending || b.saving || (b.conflict && !b.need.library)) return void b.settle();
    if (b.need.library) return void read(b, "/api/library", undefined, (r) => gotLibrary(b, r));
    if (b.need.vocab) return void read(b, "/api/lens" + (isNew(b) ? "" : "?shelf=" + encodeURIComponent(b.ref)), undefined, (r) => gotVocab(b, r));
    if (b.need.query && b.vocab.libraryTotal > 0) {
      const { version, facet } = b;
      return void read(b, "/api/lens/query", { gen: b.vocab.gen, ...target(b), facet, set: set(b) }, (r) => version === b.version && gotCount(b, r));
    }
    if (b.wantSave) return void sendSave(b);
    const list = b.list;
    if (list && list.want) {
      return void read(b, "/api/lens/games",
        { gen: b.vocab.gen, ...target(b), facet: b.facet, set: set(b), order: b.order, offset: list.rows.length },
        (r) => list === b.list && gotGames(b, r));
    }
    b.settle();
  }

  async function read(b, path, json, use) {
    const ctl = new AbortController();
    b.busy = ctl;
    let got, error = null;
    try {
      got = json === undefined ? await ask(path, { signal: ctl.signal }) : await send(path, json, { signal: ctl.signal });
    } catch (e) {
      error = e;
    }
    if (b.busy !== ctl) return; // stopped for a save or a check
    b.busy = null;
    if (!alive(b)) {
      // Signed out: the page shows its pairing form in the builder's place.
      if (current === b) leave();
      return;
    }
    if (!error) {
      try {
        use(got);
      } catch (e) {
        error = e;
      }
    }
    if (error) readFailed(b, error, path);
    paint(b);
    pump(b);
  }

  function stopReading(b) {
    const ctl = b.busy;
    b.busy = null;
    if (ctl) ctl.abort();
    clearTimeout(b.timer);
    b.timer = null;
  }

  const unreadable = () => new Error(t("The Pocket's answer could not be read."));

  function gotLibrary(b, lib) {
    b.need.library = false;
    web().S.lib = lib;
    b.names = (lib.shelves || []).map((s) => s.shownName || s.name);
  }

  function gotVocab(b, v) {
    if (!v || typeof v.gen !== "string" || !Array.isArray(v.facets) || !Array.isArray(v.orders)) throw unreadable();
    if (!isNew(b)) {
      if (!v.shelf || v.shelf.ref !== b.ref) throw unreadable();
      const s = v.shelf;
      const wasOrder = b.base ? b.base.order : null, wasPinned = b.base ? b.base.pinned : null;
      b.base = { marks: [...s.marks, ...s.missing], missing: s.missing.map((m) => id(m.facet, m.key)), shown: s.shownName || s.name, order: s.order, pinned: s.pinned };
      if (wasOrder === null || b.order === wasOrder) b.order = s.order;
      if (wasPinned === null || b.pinned === wasPinned) b.pinned = s.pinned;
      if (!b.touched) b.name = b.base.shown;
    }
    for (const m of marks(b).values()) {
      const label = labelOf({ vocab: v, labels: b.labels }, m.facet, m.key);
      b.labels.set(id(m.facet, m.key), label);
    }
    // A group the Pocket no longer offers takes no new filter: said, not dropped in silence.
    const lost = [...b.delta.values()].filter((m) => m.mark !== "off" && !v.facets.some((f) => f.id === m.facet));
    for (const m of lost) b.delta.delete(id(m.facet, m.key));
    if (lost.length) b.note = { text: t("Left out: {s}. The Pocket does not offer this filter for a shelf now.", { s: lost.map((m) => b.labels.get(id(m.facet, m.key))).join(", ") }) };
    const same = b.vocab && b.vocab.gen === v.gen && !lost.length && b.counted;
    b.vocab = v;
    b.need.vocab = false;
    b.blocked = null;
    if (!v.facets.some((f) => f.id === b.facet)) {
      b.facet = wide() && v.facets.length ? v.facets[0].id : null;
      b.drawn = VALUES;
    }
    // The same library still has the same games: only another shelf changed, so the count and the list stand.
    if (same) b.need.query = false; else changed(b);
    if (v.libraryTotal === 0) Object.assign(b, { need: { ...b.need, query: false }, counted: true, result: { total: 0, suggestedName: "", facets: [] } });
  }

  function gotCount(b, r) {
    const n = r && Array.isArray(r.order) ? r.order.length : -1;
    if (!r || !Number.isInteger(r.total) || !Array.isArray(r.facets) || n < 0 || r.counts.length !== n || r.taken.length !== n) throw unreadable();
    if (r.gen !== b.vocab.gen || r.facet !== b.facet) throw unreadable();
    b.need.query = false;
    b.counted = true;
    b.misses = 0;
    b.result = r;
    // The rows stay where the player found them for as long as the group is open; only the numbers change.
    if (!b.frozen || b.frozen.gen !== r.gen || b.frozen.facet !== r.facet) b.frozen = { gen: r.gen, facet: r.facet, order: r.order, live: r.live };
    b.numbers = new Map(r.order.map((key, i) => [key, [r.counts[i], r.taken[i]]]));
    if (isNew(b) && !b.touched) b.name = r.suggestedName || "";
  }

  function gotGames(b, r) {
    const list = b.list;
    if (!r || !Array.isArray(r.games) || r.gen !== b.vocab.gen || r.offset !== list.rows.length) throw unreadable();
    list.want = false;
    list.rows.push(...r.games);
    list.done = list.rows.length >= r.total;
    list.short = !r.games.length && !list.done;
  }

  /// What a refusal is, in the Pocket's codes. "" stands for no code at all.
  const codeOf = (e) => e.code || (e.playing ? "playing" : "");

  function readFailed(b, e, path) {
    const code = codeOf(e);
    if (path === "/api/library") {
      b.need.library = false;
      if (!["playing", "restoring", "indexing"].includes(code)) return;
    }
    if (code === "gen" || (code === "reload" && isNew(b))) {
      // Straight after a fresh vocabulary the library changed again: not a race against it.
      b.need.vocab = b.need.query = true;
      if (b.wantSave) { b.wantSave = false; b.note = { text: libraryChanged(), focus: true }; }
      if (++b.misses > 1) pause(b, RETRY);
    } else if (["reload", "gone", "changed"].includes(code) && !isNew(b)) conflict(b, code);
    else if (["indexing", "playing", "restoring"].includes(code)) block(b, code, e.waiting);
    else if (code === "busy" || e.status === 429 || e.status === 503) pause(b, e.retryAfter || RETRY);
    else {
      b.wantSave = false;
      b.hold = true;
      b.need.vocab = b.need.query = true;
      b.blocked = { kind: e.status ? "failed" : "offline", text: e.message };
    }
  }

  function pause(b, secs) {
    clearTimeout(b.timer);
    b.timer = setTimeout(() => { b.timer = null; pump(b); }, secs * 1000);
  }

  /// The Pocket is not ready. Reading the library ends soon and is asked for again; the rest ends with /api/status.
  function block(b, kind, waiting) {
    b.wantSave = false;
    b.need.vocab = b.need.query = true;
    b.blocked = { kind: kind === "indexing" && waiting ? "waiting" : kind };
    b.hold = b.blocked.kind !== "indexing";
    if (!b.hold) pause(b, RETRY);
  }

  function resume(b) {
    clearTimeout(b.timer);
    b.timer = null;
    b.hold = false;
    if (b.conflict || b.pending) return;
    b.need.vocab = b.need.query = true;
    pump(b);
  }

  function conflict(b, kind) {
    b.conflict = kind;
    b.wantSave = false;
    b.need.vocab = b.need.query = true;
  }

  function status(lens, running) {
    const b = current;
    if (!b || !alive(b) || b.pending || b.saving || b.conflict) return;
    const state = lens ? lens.state : running ? "playing" : "ready";
    if (state !== "ready") {
      block(b, state, lens && lens.waiting);
      paint(b);
    } else if (b.blocked ? b.blocked.kind !== "failed" : lens && b.vocab && (lens.gen !== b.vocab.gen || lens.shelvesRev !== b.vocab.shelvesRev)) {
      resume(b);
    }
  }

  document.addEventListener("visibilitychange", () => {
    const b = current;
    if (document.visibilityState === "visible" && b && b.blocked && b.blocked.kind === "offline") resume(b);
  });

  // --- what the player does ------------------------------------------------------------------------------------------

  /// The filters changed: a new count, and the games from the start.
  function changed(b) {
    b.version++;
    b.need.query = true;
    b.counted = false;
    if (b.list) b.list = { rows: [], want: true, done: false };
  }

  function edited(b) {
    b.note = null;
    keep(b);
    paint(b);
    pump(b);
  }

  function press(b, facet, key, mark) {
    if (locked(b)) return;
    const next = markOf(b, facet, key) === mark ? "off" : mark;
    const max = Math.max(b.vocab.limits.marks, b.base && !isNew(b) ? b.base.marks.length : 0);
    if (next !== "off" && markOf(b, facet, key) === "off" && marks(b).size >= max) {
      b.note = { text: t("A shelf takes {n} filters at most.", { n: max }), focus: true };
      return paint(b);
    }
    b.labels.set(id(facet, key), labelOf(b, facet, key));
    setMark(b, facet, key, next);
    changed(b);
    edited(b);
  }

  function openFacet(b, facet) {
    if (b.facet === facet && wide()) return;
    b.facet = b.facet === facet ? null : facet;
    b.frozen = null;
    b.numbers = null;
    b.drawn = VALUES;
    b.version++;
    b.need.query = true;
    paint(b);
    pump(b);
  }

  function startOver(b) {
    if (locked(b)) return;
    const was = b.base && !isNew(b) ? b.base : { shown: "", order: "name", pinned: true };
    b.delta.clear();
    Object.assign(b, { name: was.shown, touched: false, order: was.order, pinned: was.pinned, turnOn: false, badName: false });
    changed(b);
    edited(b);
    b.el.title.focus();
  }

  function show(b) {
    if (!b.vocab || b.conflict) return;
    if (!b.list) b.list = { rows: [], want: true, done: false };
    if (b.counted && b.result.total === 0) b.list.want = false;
    paint(b);
    b.el.gamesHead.focus({ preventScroll: true });
    b.el.games.scrollIntoView({ block: "start" });
    b.reveal = b.list.want; // the page is too short to get there until the games are in it
    pump(b);
  }

  /// The filters of a shelf that is gone or changed, as the start of a new one. The player goes over them and saves.
  function detach(b) {
    const all = marks(b);
    b.delta = new Map([...all].map(([k, m]) => [k, { facet: m.facet, key: m.key, mark: m.mark }]));
    Object.assign(b, { detached: true, base: null, conflict: null, vocab: null, frozen: null, result: null, names: null });
    if (!b.touched) b.name = "";
    b.note = { text: t("This is a new shelf now. Check its filters, then save it.") };
    changed(b);
    keep(b);
    paint(b);
    b.el.title.focus();
    pump(b);
  }

  function toShelves() {
    leave();
    web().S.lib = null; // read anew by the list
    location.hash = "#/shelves";
  }

  // --- saving --------------------------------------------------------------------------------------------------------

  const libraryChanged = () => t("Your library changed. Check the result and save again.");

  /// The name as the Pocket takes it, or what is wrong with it.
  function checkName(b) {
    const name = b.name.replace(/\s+/g, " ").trim();
    const max = b.vocab.limits.name;
    if (!name) return { bad: t("Give the shelf a name.") };
    if (/[\u0000-\u001f\u007f-\u009f\u200b]/.test(b.name)) return { bad: t("The name has a character the Pocket cannot use.") };
    if ([...name].length > max) return { bad: t("The name can have {n} characters at most.", { n: max }) };
    return { name };
  }

  const full = (b) => isNew(b) && b.vocab && b.vocab.shelfCount >= b.vocab.limits.shelves;

  function pressSave(b) {
    if (locked(b) || !b.vocab || b.blocked || b.conflict || full(b)) return;
    b.names = null;
    if (!isNew(b) && !dirty(b)) b.note = { text: t("Nothing has changed yet."), focus: true };
    else if (checkName(b).bad && (b.touched || b.counted)) return badName(b, checkName(b).bad);
    else if (!b.vocab.lensOn && !b.turnOn) return lensOff(b);
    else {
      // The number on screen is older than the last tap: count first, the save follows by itself.
      b.wantSave = true;
      b.note = null;
    }
    paint(b);
    pump(b);
  }

  function lensOff(b) {
    b.note = { text: t("Lens is off on the Pocket. Tick “Turn Lens on” to save this shelf.") };
    paint(b);
    b.el.turnOn.focus();
  }

  function badName(b, text) {
    b.wantSave = false;
    b.badName = true;
    b.note = { text };
    paint(b);
    b.el.name.focus();
  }

  function sendSave(b) {
    const { name, bad } = checkName(b);
    if (bad) return badName(b, bad);
    const once = [...crypto.getRandomValues(new Uint8Array(16))].map((x) => x.toString(16).padStart(2, "0")).join("");
    const body = { gen: b.vocab.gen, once };
    if (isNew(b)) Object.assign(body, { new: true, set: set(b), name, order: b.order, pinned: b.pinned, turnOnLens: !b.vocab.lensOn });
    else {
      Object.assign(body, { ref: b.ref, set: set(b) });
      if (b.touched && name !== b.base.shown) body.name = name;
      if (b.order !== b.base.order) body.order = b.order;
      if (b.pinned !== b.base.pinned) body.pinned = b.pinned;
      if (!b.vocab.lensOn) body.turnOnLens = true;
    }
    b.wantSave = false;
    if (body.set.length > b.vocab.limits.marks || new Blob([JSON.stringify(body)]).size > BODY) {
      b.note = { text: t("These are too many changes for one save. Undo some of them."), focus: true };
      return paint(b);
    }
    // Without the pair on record a lost answer could never be cleared up, so nothing leaves without it.
    b.pending = { gen: body.gen, once };
    if (!keep(b)) {
      b.pending = null;
      b.note = { text: t("This browser cannot keep the draft, so nothing was sent. Leave private browsing or free some space, then try again."), focus: true };
      return paint(b);
    }
    b.saving = true;
    run(b.key, name, "save", send("/api/lens/shelf", body), saveOutcome);
    paint(b);
  }

  function checkAgain(b) {
    if (!b.pending || jobs.has(b.key)) return;
    stopReading(b);
    b.saving = true;
    run(b.key, b.name, "check", send("/api/lens/saved", { gen: b.pending.gen, once: b.pending.once }), checkOutcome);
    paint(b);
  }

  // Refusals that say for certain that nothing was written.
  const REFUSED = ["gen", "gone", "changed", "reload", "name_taken", "full", "lens_off", "invalid", "card", "spent", "indexing", "playing", "restoring"];
  const NOT_TAKEN = [400, 401, 403, 405, 413, 421];

  function saveOutcome(r, e) {
    if (r && r.ok === true && typeof r.ref === "string" && typeof r.gen === "string") return { kind: "saved" };
    if (!e) return { kind: "unclear" };
    const code = codeOf(e);
    if (REFUSED.includes(code) || (!code && NOT_TAKEN.includes(e.status))) return { kind: "refused", code: code || "http", waiting: e.waiting, text: e.message };
    return { kind: "unclear" };
  }

  function checkOutcome(r, e) {
    if (e || !r) return { kind: "unclear" };
    if (r.state === "saved" && typeof r.ref === "string") return { kind: "saved" };
    if (r.state === "refused" && typeof r.code === "string") return { kind: "refused", code: r.code };
    if (r.state === "not_saved") return { kind: "refused", code: "not_saved" };
    if (r.state === "spent" || r.state === "restarted") return { kind: "refused", code: "spent" };
    return { kind: "unclear" };
  }

  async function run(key, name, kind, request, judge) {
    jobs.set(key, kind);
    let outcome;
    try {
      outcome = judge(await request, null);
    } catch (e) {
      outcome = judge(null, e);
    }
    jobs.delete(key);
    const b = current && current.key === key && alive(current) ? current : null;
    if (b) b.saving = false;
    if (outcome.kind === "saved") {
      dropDraft(key);
      web().toast(t("Saved “{s}”", { s: name }));
      if (b) return toShelves();
      return refreshList();
    }
    if (outcome.kind === "refused") {
      const d = readDraft(key);
      if (d) writeDraft(key, { ...d, pending: null });
    }
    if (!b) return web().toast(outcome.kind === "unclear" ? t("Not sure “{s}” was saved. Open its filters to check.", { s: name }) : t("“{s}” was not saved. Its filters are kept.", { s: name }), true);
    if (outcome.kind === "refused") refused(b, outcome);
    paint(b);
    if (b.pending) b.el.message.querySelector("button").focus({ preventScroll: true });
    else if (b.conflict || b.blocked) b.el.message.focus({ preventScroll: true });
    pump(b);
  }

  /// Saved after the player went on: the list of shelves shows it.
  async function refreshList() {
    try {
      web().S.lib = await ask("/api/library", {});
      if (location.hash === "#/shelves") web().route();
    } catch (e) {
      // The list is read again when it opens.
    }
  }

  function refused(b, { code, waiting, text }) {
    b.pending = null;
    b.need.vocab = b.need.query = true;
    const note = (text) => { b.note = { text, focus: true }; };
    const lists = () => { b.need.library = true; };
    switch (code) {
      case "gen": return note(libraryChanged());
      case "gone": case "changed": case "reload":
        if (isNew(b)) return note(libraryChanged()); // no shelf yet to be in conflict with: the Pocket started anew
        lists();
        return conflict(b, code);
      case "indexing": case "playing": case "restoring": return block(b, code, waiting);
      case "name_taken": return badName(b, t("Another shelf has this name. Choose a different one."));
      case "full": return note(t("The Pocket has no room for another smart shelf."));
      case "lens_off":
        b.turnOn = false;
        if (b.vocab) b.vocab.lensOn = false; // not read yet when the page was reloaded with the question open
        return lensOff(b);
      case "card": lists(); return note(t("The Pocket couldn't save it."));
      case "spent": lists(); return note(t("Check your shelves, then save again if it's missing."));
      case "not_saved": return note(t("It was not saved."));
      case "http": return note(text + " " + t("Reload this page, then save again."));
      default: return note(t("The Pocket did not accept this shelf. Check its name and filters."));
    }
  }

  // --- drawing -------------------------------------------------------------------------------------------------------
  // The parts are made once and then only changed, so the focus and the scroll place stay with the player.

  function build(b) {
    const { $ } = web();
    const el = (b.el = {});
    const main = $("main");
    // Only the number of games is read out while the builder is open, not the whole page with every tap.
    b.live = main.getAttribute("aria-live");
    main.setAttribute("aria-live", "off");
    document.documentElement.classList.add("lens-on");

    el.title = h("h2", { class: "lens-title", tabindex: "-1" });
    el.count = h("p", { class: "lens-count", role: "status" });
    const other = b.other;
    el.other = other ? h("p", { class: "lens-other quiet" }, t("An earlier save is still open: “{s}”.", { s: other.name }), " ", h("a", { href: other.href }, t("Check it"))) : null;
    el.chips = h("div", { class: "lens-chips", role: "group", "aria-label": t("Filters") });
    el.hint = h("p", { class: "quiet small lens-hint" });
    el.reset = h("button", { type: "button", class: "lens-reset", "data-focus": "reset", onclick: () => startOver(b) });
    el.head = h("div", { class: "lens-head" },
      h("a", { class: "back", href: "#/shelves" }, t("Shelves")), h("div", { class: "lens-line" }, el.title, el.count), el.other, el.chips, el.hint);

    el.pick = h("p", { class: "quiet lens-pick" }, t("Pick a group to see its filters."));
    el.legend = h("p", { class: "lens-legend quiet small" },
      h("span", {}, h("span", { class: "lens-sign include" }), t("Include")), h("span", {}, h("span", { class: "lens-sign exclude" }), t("Exclude")));
    el.rows = h("ul", { class: "lens-rows" });
    el.more = h("button", { type: "button", class: "lens-more", onclick: () => { b.drawn += VALUES; paintValues(b); } }, t("Show more"));
    el.values = h("div", { class: "lens-values", id: "lens-values", role: "group" }, el.legend, el.rows, el.more);
    el.facets = h("div", { class: "lens-facets", role: "group", "aria-label": t("Filter groups") });
    b.tabs = new Map();
    b.rows = new Map();

    el.name = h("input", { type: "text", id: "lens-name", autocomplete: "off", "aria-describedby": "lens-text", oninput: () => {
      b.name = el.name.value;
      b.touched = true;
      b.badName = false;
      edited(b);
    } });
    el.suggest = h("button", { type: "button", class: "lens-suggest", onclick: () => {
      if (locked(b)) return;
      b.name = b.result.suggestedName;
      b.touched = !isNew(b);
      b.badName = false;
      edited(b);
      el.name.focus();
    } });
    el.order = h("select", { id: "lens-order", onchange: () => {
      b.order = el.order.value;
      if (b.list) b.list = { rows: [], want: true, done: false };
      edited(b);
    } });
    el.pinned = h("input", { type: "checkbox", onchange: () => { b.pinned = el.pinned.checked; edited(b); } });
    el.turnOn = h("input", { type: "checkbox", onchange: () => { b.turnOn = el.turnOn.checked; edited(b); } });
    el.turnOnBox = h("div", { class: "lens-off" },
      h("p", {}, t("Lens is off on the Pocket. Saving turns it on, so the shelf shows on Home.")),
      h("label", { class: "lens-check" }, el.turnOn, t("Turn Lens on")));
    el.details = h("section", { class: "lens-card" },
      h("h3", {}, t("Shelf")),
      h("label", { class: "lens-field", for: "lens-name" }, t("Name")), el.name, el.suggest,
      h("label", { class: "lens-field", for: "lens-order" }, t("Order")), el.order,
      h("label", { class: "lens-check" }, el.pinned, t("Show on Home")), el.turnOnBox);

    el.gamesHead = h("h3", { tabindex: "-1" }, t("Games"));
    el.gamesNote = h("p", { class: "quiet" });
    el.gameRows = h("ul", { class: "shelf" });
    el.gamesMore = h("button", { type: "button", class: "lens-more", onclick: () => {
      if (!b.list || b.list.want) return;
      b.list.want = true;
      paint(b);
      pump(b);
    } }, t("Show more"));
    el.games = h("section", { class: "lens-games" }, el.gamesHead, el.gameRows, el.gamesNote, el.gamesMore);

    el.loading = h("p", { class: "quiet lens-loading" }, t("Loading…"));
    el.empty = h("div", { class: "lens-empty" }, h("p", { class: "quiet" }, t("No games on the Pocket yet.")),
      document.querySelector('#tabs [data-tab="upload"]') ? h("a", { class: "button", href: "#/upload" }, t("Upload")) : null);

    el.message = h("div", { class: "lens-message", id: "lens-text", tabindex: "-1" });
    el.barCount = h("span", { class: "lens-bar-count", "aria-hidden": "true" });
    el.show = h("button", { type: "button", onclick: () => show(b) }, t("Show"));
    el.save = h("button", { type: "button", class: "primary", onclick: () => pressSave(b) }, t("Save shelf"));
    el.bar = h("div", { class: "lens-bar" }, el.message, h("div", { class: "lens-actions" }, el.barCount, el.show, el.save));

    el.side = h("div", { class: "lens-side" }, el.details, el.games);
    el.body = h("div", { class: "lens-body" }, el.facets, el.side);
    b.root = h("div", { class: "lens" }, el.head, el.loading, el.empty, el.body, el.bar);
    // The bar grows with its message: what is brought into view stays clear of it at any height.
    b.watch = new ResizeObserver(() => document.documentElement.style.setProperty("--lens-bar", el.bar.offsetHeight + "px"));
    b.watch.observe(el.bar);
    web().view(b.root);
  }

  /// Runs `change` on the parts in `box`; the control that had the focus has it again afterwards, by its own name.
  function keepFocus(box, change, instead) {
    const had = document.activeElement;
    const name = had && had !== document.body && box.contains(had) ? had.dataset.focus : null;
    change();
    if (!name || document.activeElement === had) return;
    const again = [...box.querySelectorAll("button")].find((x) => x.dataset.focus === name) || (instead && instead());
    if (again) again.focus({ preventScroll: true });
  }

  const text = (el, s) => { if (el.textContent !== s) el.textContent = s; };
  const flag = (el, name, on) => el.setAttribute(name, on ? "true" : "false");

  function paint(b) {
    if (!alive(b)) return;
    const { el, vocab } = b;
    const ready = Boolean(vocab), empty = ready && vocab.libraryTotal === 0;
    const lock = locked(b);
    b.root.classList.toggle("locked", lock);

    text(el.title, isNew(b) ? t("New smart shelf") : b.base ? b.base.shown : t("Change filters"));
    const total = !ready || (b.blocked && !b.counted) ? "" : b.result ? gamesText(b.result.total) : "";
    text(el.count, total);
    text(el.barCount, total);
    for (const x of [el.count, el.barCount]) x.classList.toggle("stale", ready && !b.counted);

    paintChips(b);
    const none = ready && b.counted && b.result.total === 0 && !empty;
    text(el.hint, none ? t("No games match. Remove a filter to see games again.")
      : b.base && !isNew(b) && b.base.missing.some((k) => marks(b).has(k)) ? t("Dashed filters match nothing in your library now.")
      : ready && !empty && !marks(b).size ? t("No filters yet, so this shelf shows every game.") : "");
    el.hint.hidden = !el.hint.textContent;

    el.loading.hidden = ready || Boolean(b.blocked || b.conflict || b.pending);
    el.empty.hidden = !empty;
    el.body.hidden = !ready || empty;
    el.bar.hidden = empty && !b.blocked;
    if (ready && !empty) {
      paintFacets(b);
      paintValues(b);
      paintDetails(b, lock);
    }
    paintGames(b);
    paintBar(b, lock);
  }

  function paintChips(b) {
    const { el } = b;
    const all = [...marks(b).values()];
    const missing = (m) => Boolean(b.base && !isNew(b) && b.base.missing.includes(id(m.facet, m.key)));
    const changedNow = dirty(b) && Boolean(b.vocab) && !b.conflict;
    const look = JSON.stringify([all.map((m) => [m.facet, m.key, m.mark, labelOf(b, m.facet, m.key), missing(m)]), changedNow, isNew(b), locked(b), Boolean(b.vocab)]);
    if (look === b.chipLook) return;
    b.chipLook = look;
    const at = [...el.chips.children].findIndex((x) => x.contains(document.activeElement));
    text(el.reset, isNew(b) ? t("Clear filters") : t("Undo changes"));
    keepFocus(el.chips, () => web().fill(el.chips, all.map((m) => {
      const label = labelOf(b, m.facet, m.key);
      const words = m.mark === "exclude" ? t("not {s}", { s: label }) : label;
      const drop = h("button", { type: "button", "data-focus": "chip:" + id(m.facet, m.key), "aria-label": t("Remove {s}", { s: words }), "aria-disabled": locked(b) || !b.vocab ? "true" : null,
        onclick: () => b.vocab && press(b, m.facet, m.key, m.mark) });
      return h("span", { class: "lens-chip " + m.mark + (missing(m) ? " missing" : "") }, h("span", { class: "lens-chip-name" }, words), drop);
    }), changedNow && !locked(b) ? el.reset : null), () => {
      const left = [...el.chips.children];
      const next = left[Math.min(at, left.length - 1)];
      return next ? next.querySelector("button") || next : el.title;
    });
  }

  function paintFacets(b) {
    const { el, vocab } = b;
    const picked = new Map();
    for (const m of marks(b).values()) {
      const n = picked.get(m.facet) || { include: 0, exclude: 0 };
      n[m.mark]++;
      picked.set(m.facet, n);
    }
    const live = new Map(b.result ? b.result.facets.map((f) => [f.id, f.live]) : []);
    const order = b.result ? b.result.facets.map((f) => f.id).filter((f) => facetOf(b, f)) : [];
    for (const f of vocab.facets) if (!order.includes(f.id)) order.push(f.id);
    for (const [f, tab] of b.tabs) if (!order.includes(f)) { tab.remove(); b.tabs.delete(f); }
    for (const f of vocab.facets) {
      let tab = b.tabs.get(f.id);
      if (!tab) {
        tab = h("button", { type: "button", class: "lens-facet", "data-focus": "facet:" + f.id, onclick: () => openFacet(b, f.id) });
        b.tabs.set(f.id, tab);
      }
      const n = picked.get(f.id) || { include: 0, exclude: 0 };
      const look = JSON.stringify([f.label, n]);
      if (tab.dataset.look !== look) {
        tab.dataset.look = look;
        web().fill(tab, h("span", { class: "lens-facet-name" }, f.label),
          n.include ? h("span", { class: "lens-badge" }, h("span", { class: "lens-sign include" }), String(n.include)) : null,
          n.exclude ? h("span", { class: "lens-badge" }, h("span", { class: "lens-sign exclude" }), String(n.exclude)) : null);
        const said = [n.include ? t("{n} included", { n: n.include }) : "", n.exclude ? t("{n} excluded", { n: n.exclude }) : ""].filter(Boolean);
        tab.setAttribute("aria-label", [f.label, ...said].join(", "));
      }
      const on = f.id === b.facet;
      flag(tab, "aria-expanded", on);
      if (on) tab.setAttribute("aria-controls", "lens-values"); else tab.removeAttribute("aria-controls");
      tab.classList.toggle("on", on);
      tab.classList.toggle("dim", live.get(f.id) === false && !n.include && !n.exclude);
    }
    el.facets.style.setProperty("--groups", String(order.length));

    // The open group stays where it is on the page; the others move around it.
    const parts = order.map((f) => b.tabs.get(f));
    const at = order.indexOf(b.facet);
    parts.splice(at + 1, 0, at < 0 ? el.pick : el.values);
    const now = [...el.facets.children];
    if (now.length === parts.length && now.every((x, i) => x === parts[i])) return;
    const fixed = at < 0 ? null : parts[at];
    const top = fixed && fixed.parentNode === el.facets ? fixed.getBoundingClientRect().top : null;
    keepFocus(el.facets, () => {
      if (top === null) return el.facets.replaceChildren(...parts);
      el.pick.remove();
      for (const x of parts.slice(0, at)) el.facets.insertBefore(x, fixed);
      if (el.values.previousSibling !== fixed) fixed.after(el.values);
      el.facets.append(...parts.slice(at + 2));
    });
    if (top !== null) window.scrollBy(0, fixed.getBoundingClientRect().top - top);
  }

  function paintValues(b) {
    const { el, frozen, numbers } = b;
    const f = facetOf(b, b.facet);
    if (!f) return;
    el.values.setAttribute("aria-label", f.label);
    if (!frozen) {
      b.rowsOf = null;
      b.rows.clear();
      el.more.hidden = true;
      return el.rows.replaceChildren(h("li", { class: "quiet lens-wait" }, t("Loading…")));
    }
    if (b.rowsOf !== frozen) {
      const same = b.rowsOf && b.rowsOf.facet === frozen.facet;
      b.rowsOf = frozen;
      if (!same) el.values.scrollTop = 0;
      keepFocus(el.rows, () => {
        b.rows.clear();
        el.rows.replaceChildren();
        drawRows(b);
      }, () => b.tabs.get(b.facet));
    }
    drawRows(b);
    el.more.hidden = b.drawn >= frozen.order.length;
    for (const [key, row] of b.rows) {
      const mark = markOf(b, b.facet, key);
      const [count, taken] = numbers.get(key) || [0, 0];
      const off = mark === "exclude";
      text(row.count, off && taken ? "\u2212" + taken : String(off ? 0 : count));
      row.li.classList.toggle("dim", mark === "off" && !count);
      flag(row.include, "aria-pressed", mark === "include");
      flag(row.exclude, "aria-pressed", off);
      for (const x of [row.include, row.exclude]) locked(b) ? x.setAttribute("aria-disabled", "true") : x.removeAttribute("aria-disabled");
    }
    el.rows.classList.toggle("stale", !b.counted);
  }

  function drawRows(b) {
    const { order, facet, live } = b.frozen;
    for (let i = b.rows.size; i < Math.min(b.drawn, order.length); i++) {
      const key = order[i];
      const label = labelOf(b, facet, key);
      const knob = (mark, words) => h("button", { type: "button", class: "lens-knob " + mark, "data-focus": mark + ":" + id(facet, key), "aria-label": words, title: words,
        onclick: () => press(b, facet, key, mark) });
      const row = { count: h("span", { class: "lens-n" }), include: knob("include", t("Include {s}", { s: label })), exclude: knob("exclude", t("Exclude {s}", { s: label })) };
      row.li = h("li", { class: "lens-row" + (i === live && i > 0 ? " rest" : "") }, h("span", { class: "lens-row-name" }, label), row.count, row.include, row.exclude);
      b.rows.set(key, row);
      b.el.rows.append(row.li);
    }
  }

  function paintDetails(b, lock) {
    const { el, vocab } = b;
    if (el.name.value !== b.name) el.name.value = b.name;
    el.name.readOnly = lock;
    b.badName ? el.name.setAttribute("aria-invalid", "true") : el.name.removeAttribute("aria-invalid");
    const suggestion = b.counted && marks(b).size ? b.result.suggestedName : "";
    el.suggest.hidden = lock || !suggestion || suggestion === b.name;
    text(el.suggest, t("Use “{s}”", { s: suggestion }));
    const orders = JSON.stringify(vocab.orders);
    if (el.order.dataset.look !== orders) {
      el.order.dataset.look = orders;
      el.order.replaceChildren(...vocab.orders.map((o) => h("option", { value: o.id }, o.label)));
    }
    el.order.value = b.order;
    el.pinned.checked = b.pinned;
    el.turnOn.checked = b.turnOn;
    el.turnOnBox.hidden = vocab.lensOn;
    for (const x of [el.order, el.pinned, el.turnOn]) x.disabled = lock;
  }

  function gameRow(g) {
    const art = g.cover ? h("img", { src: boxArtUrl(g), alt: "", loading: "lazy" }) : h("span", { class: "tile", stripe: g.stripe }, (g.name || "?").slice(0, 1));
    return h("li", {}, h("a", { class: "spine", href: "#/game/" + encodeURIComponent(g.id), stripe: g.stripe }, art,
      h("span", { class: "lens-game" }, h("span", { class: "name" }, g.name), h("span", { class: "quiet small" }, g.systemName)),
      h("span", { class: "side" }, mark(g.status))));
  }

  function paintGames(b) {
    const { el, list } = b;
    el.games.hidden = !list;
    if (!list) return;
    if (b.drawnList !== list) {
      b.drawnList = list;
      el.gameRows.replaceChildren();
    }
    const from = el.gameRows.children.length;
    const rows = list.rows.slice(from).map(gameRow);
    el.gameRows.append(...rows);
    const none = b.counted && b.result.total === 0;
    if (none) list.want = false;
    text(el.gamesNote, none ? t("No games match.") : list.short ? t("The Pocket sent fewer games than it counted. Try again.") : !list.rows.length ? t("Loading…") : "");
    el.gamesNote.hidden = !el.gamesNote.textContent;
    const hadFocus = document.activeElement === el.gamesMore;
    el.gamesMore.hidden = none || list.done || !list.rows.length;
    flag(el.gamesMore, "aria-disabled", list.want);
    if (b.reveal && !list.want) {
      b.reveal = false;
      el.games.scrollIntoView({ block: "start" });
    }
    if (hadFocus && el.gamesMore.hidden) (rows.length ? rows[0].querySelector("a") : el.gamesHead).focus({ preventScroll: true });
  }

  /// What stands above the buttons: the one thing that matters most now, with what can be done about it.
  function message(b) {
    const action = (label, go, primary) => h("button", { type: "button", class: primary ? "primary" : "", "data-focus": label, onclick: go }, label);
    if (b.pending) {
      return b.saving ? null : { alert: true, text: t("Not sure “{s}” was saved.", { s: b.name }), actions: [action(t("Check again"), () => checkAgain(b), true)] };
    }
    if (b.conflict) {
      const said = b.conflict === "changed" ? t("This shelf changed on the Pocket.") : b.conflict === "gone" ? t("This shelf is no longer there.") : t("The Pocket restarted since you opened this shelf.");
      const back = () => { dropDraft(b.key); toShelves(); };
      return dirty(b) && b.base
        ? { alert: true, text: said, actions: [action(t("Use as a new shelf"), () => detach(b), true), action(t("Discard my changes"), back)] }
        : { alert: true, text: said, actions: [action(t("Back to shelves"), back, true)] };
    }
    if (b.blocked) {
      switch (b.blocked.kind) {
        case "indexing": return { text: t("Curator is reading your library. This takes a moment.") };
        case "waiting": return { text: t("New games are waiting. Go to Home on the Pocket to add them.") };
        case "playing": return { text: t("A game is running. Your filters stay here until it ends.") };
        case "restoring": return { text: t("The Pocket is restoring a backup. Your filters stay here until it is done.") };
        default: return { alert: true, text: b.blocked.text, actions: [action(t("Try again"), () => resume(b), true)] };
      }
    }
    if (b.note) return { alert: true, text: b.note.text };
    if (full(b)) return { text: t("The Pocket has {n} smart shelves, and that is the most it takes. Delete one to make a new one.", { n: b.vocab.shelfCount }) };
    return null;
  }

  function paintBar(b, lock) {
    const { el } = b;
    const m = message(b);
    const names = b.names && (b.conflict || b.note) ? b.names : null;
    const look = m ? JSON.stringify([m.text, m.alert, (m.actions || []).map((x) => x.dataset.focus), names]) : "";
    if (look !== b.barLook) {
      b.barLook = look;
      el.message.hidden = !m;
      el.message.classList.toggle("alert", Boolean(m && m.alert));
      keepFocus(el.message, () => web().fill(el.message, m ? [h("p", {}, m.text),
        names ? h("p", { class: "small quiet" }, names.length ? t("On the Pocket now: {s}", { s: names.join(", ") }) : t("There are no smart shelves on the Pocket now.")) : null,
        m.actions ? h("div", { class: "lens-message-actions" }, m.actions) : null] : []), () => el.save);
    }
    const busy = b.saving || b.wantSave;
    text(el.save, busy ? (jobs.get(b.key) === "check" ? t("Checking…") : t("Saving…")) : t("Save shelf"));
    flag(el.save, "aria-disabled", lock || !b.vocab || Boolean(b.blocked || b.conflict) || full(b));
    flag(el.show, "aria-disabled", !b.vocab || Boolean(b.blocked || b.conflict));
    if (b.note && b.note.focus && m && m.text === b.note.text) {
      b.note.focus = false;
      el.message.focus({ preventScroll: true });
    }
  }

  window.PocketLens = { open, status, leave, forget, use: (api) => { ask = api; } };
})();
