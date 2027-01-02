// Verifies the web companion's mobile polish at 390 px across all six languages (en, de, es, fr, it, pt):
//   1. No tab cut off at 390 px (tabs wrap cleanly, all 6 tabs including Stats and More stay visible).
//   2. Available-update badge ("new: 0.6.1") is not repeated in the footer or active More tab on #/more and #/updates.
//   3. Download buttons are unambiguous in every language (never German "Laden" / "laden").
//   4. Stats week chart shows 7 distinct, unambiguous weekday labels (never "S S M D M D F").
//   5. Stats tiles keep "4 h 55 min" on one line and system bars do not clip long console names at 390 px.
// Usage: node tests/web_mobile_polish.js <repo-root>
//
// The Lens builder (lens.js, lens.css) is checked in a real Chromium, by clicks and by what goes over the network:
//   PLAYWRIGHT=<playwright/index.mjs> node tests/web_mobile_polish.js <repo-root> --lens=mock [--only=<part of a case's name>]
// serves the page from memory with a stand-in of the Pocket, whose answers are the examples of the HTTP contract
// (EXAMPLES), and adds what index.html and app.js do not have yet: the two files and their start. --lens=page is the
// same with the page exactly as it is served. Pictures go to $LENS_PROOF, else to a new temporary folder.
"use strict";
const assert = require("assert");
const fs = require("fs");
const path = require("path");
const vm = require("vm");

const ROOT = process.argv[2] || process.cwd();
const OPTIONS = process.argv.slice(3);
const PAGE = path.join(ROOT, "src", "web", "page");
const I18N = path.join(ROOT, "assets", "i18n");
const LANGS = ["en", "de", "es", "fr", "it", "pt"];

// The page as served on every host but dArkOS (src/web/assets.rs::index fills the Upload tab in).
const INDEX_HTML = fs.readFileSync(path.join(PAGE, "index.html"), "utf8")
  .replace("{{upload_tab}}", '<a href="#/upload" data-tab="upload">Upload</a>');
const APP_CSS = fs.readFileSync(path.join(PAGE, "app.css"), "utf8");
const MEDIA_CSS = fs.readFileSync(path.join(PAGE, "media-update.css"), "utf8");
const APP_JS = fs.readFileSync(path.join(PAGE, "app.js"), "utf8");
const SAVES_JS = fs.readFileSync(path.join(PAGE, "saves.js"), "utf8");
const COVER_JS = fs.readFileSync(path.join(PAGE, "cover-diagnostics.js"), "utf8");
const MEDIA_JS = fs.readFileSync(path.join(PAGE, "media-update.js"), "utf8");

function loadTsv(lang) {
  if (lang === "en") return {};
  const map = {};
  const raw = fs.readFileSync(path.join(I18N, lang + ".tsv"), "utf8");
  for (const line of raw.split(/\r?\n/)) {
    if (!line || line.startsWith("#")) continue;
    const tab = line.indexOf("\t");
    if (tab > 0) map[line.slice(0, tab)] = line.slice(tab + 1);
  }
  return map;
}

const TABLES = Object.fromEntries(LANGS.map((l) => [l, loadTsv(l)]));

function tr(lang, en, vars) {
  const table = TABLES[lang] || {};
  let s = Object.prototype.hasOwnProperty.call(table, en) ? table[en] : en;
  if (vars) s = s.replace(/\{(\w+)\}/g, (m, k) => (k in vars ? String(vars[k]) : m));
  return s;
}

// --- tiny CSS rule collector for a given viewport width --------------------------------------------------------------

function stripComments(css) {
  return css.replace(/\/\*[\s\S]*?\*\//g, "");
}

function collectCssRules(css, viewportWidth) {
  const src = stripComments(css);
  const rules = [];
  let i = 0;
  function parseBlock(endAt) {
    while (i < endAt) {
      while (i < endAt && /\s/.test(src[i])) i++;
      if (i >= endAt) break;
      const brace = src.indexOf("{", i);
      if (brace < 0 || brace >= endAt) break;
      const header = src.slice(i, brace).trim();
      let depth = 1, j = brace + 1;
      while (j < endAt && depth > 0) {
        if (src[j] === "{") depth++;
        else if (src[j] === "}") depth--;
        j++;
      }
      const bodyStart = brace + 1, bodyEnd = j - 1;
      if (header.startsWith("@media")) {
        const maxM = /max-width:\s*(\d+)px/.exec(header);
        const minM = /min-width:\s*(\d+)px/.exec(header);
        const schemeM = /prefers-color-scheme/.test(header);
        const matches = (!maxM || viewportWidth <= Number(maxM[1]))
          && (!minM || viewportWidth >= Number(minM[1]))
          && !schemeM;
        if (matches) {
          i = bodyStart;
          parseBlock(bodyEnd);
        }
      } else if (!header.startsWith("@")) {
        const decls = {};
        for (const part of src.slice(bodyStart, bodyEnd).split(";")) {
          const colon = part.indexOf(":");
          if (colon > 0) decls[part.slice(0, colon).trim()] = part.slice(colon + 1).trim();
        }
        for (const sel of header.split(",")) {
          rules.push({ selector: sel.trim(), decls });
        }
      }
      i = j;
    }
  }
  parseBlock(src.length);
  return rules;
}

function computedFor(rules, selector) {
  const out = {};
  for (const r of rules) {
    if (r.selector === selector) Object.assign(out, r.decls);
  }
  return out;
}

function parsePaddingX(padStr) {
  if (!padStr) return 0;
  const nums = padStr.split(/\s+/).map((v) => parseFloat(v) || 0);
  if (nums.length === 1) return nums[0] * 2;
  if (nums.length === 2 || nums.length === 3) return nums[1] * 2;
  return nums[1] + nums[3];
}

function parseGapX(gapStr) {
  if (!gapStr) return 0;
  const nums = gapStr.split(/\s+/).map((v) => parseFloat(v) || 0);
  return nums.length >= 2 ? nums[1] : nums[0];
}

function parseFontPx(val, fallback) {
  if (!val) return fallback;
  const m = /(\d+(?:\.\d+)?)px/.exec(val);
  return m ? Number(m[1]) : fallback;
}

// Conservative Barlow proportional text width estimate (matches real headless Chromium within ~5%).
function estimateTextWidth(text, fontPx) {
  let units = 0;
  for (const ch of text) {
    if ("ilI1.,:;!'| ".includes(ch)) units += 0.28;
    else if ("fjrt".includes(ch)) units += 0.36;
    else if ("mwMW".includes(ch)) units += 0.80;
    else if (ch >= "A" && ch <= "Z") units += 0.62;
    else units += 0.50;
  }
  return units * fontPx;
}

// --- minimal DOM harness (for app.js + media-update.js + saves.js) ---------------------------------------------------

class Node {}
class Text extends Node {
  constructor(s) { super(); this.data = String(s); }
  get text() { return this.data; }
}
class El extends Node {
  constructor(tag, clientWidth = 358) {
    super();
    this.tag = tag;
    this.attrs = {};
    this.kids = [];
    this.className = "";
    this.hidden = false;
    this.dataset = {};
    this.value = "";
    this._clientWidth = clientWidth;
    this.style = { setProperty() {} };
    const el = this;
    this.classList = {
      toggle(c, on) {
        const set = new Set(el.className.split(/\s+/).filter(Boolean));
        const next = on === undefined ? !set.has(c) : Boolean(on);
        if (next) set.add(c); else set.delete(c);
        el.className = [...set].join(" ");
      },
      add(c) { this.toggle(c, true); },
      remove(c) { this.toggle(c, false); },
      contains(c) { return el.className.split(/\s+/).includes(c); },
    };
  }
  // As the page's CSP: a style attribute or an on… handler in the markup does nothing in a browser, so it fails here.
  setAttribute(k, v) { if (/^(style|on.*)$/i.test(k)) throw new Error("the page's CSP drops this attribute: " + k); this.attrs[k] = String(v); if (k === "class") this.className = String(v); }
  getAttribute(k) { return this.attrs[k]; }
  addEventListener() {}
  append(...k) { for (const x of k) this.kids.push(x instanceof Node ? x : new Text(x)); }
  replaceChildren(...k) { this.kids = []; this.append(...k); }
  replaceWith() {}
  remove() {}
  set textContent(s) { this.kids = [new Text(s)]; }
  get textContent() { return this.text; }
  get text() { return this.kids.map((k) => k.text).join(""); }
  focus() {}
  click() {}
  get clientWidth() { return this._clientWidth; }
  all() { return [this, ...this.kids.filter((k) => k instanceof El).flatMap((k) => k.all())]; }
  querySelectorAll(sel) {
    const s = sel.trim();
    const attrM = /\[data-tab="([^"]+)"\]/.exec(s);
    if (attrM) return this.all().filter((e) => e !== this && e.dataset.tab === attrM[1]);
    const last = s.split(/\s+/).pop();
    const [tag, cls] = last.startsWith(".") ? [null, last.slice(1)] : last.split(".");
    return this.all().filter((e) => e !== this && (!tag || e.tag === tag) && (!cls || e.className.split(/\s+/).includes(cls)));
  }
  querySelector(sel) { return this.querySelectorAll(sel)[0] || null; }
}

function makeApp(lang, extraData) {
  const els = {};
  for (const id of ["battery", "now", "main", "who", "version", "tabs", "diagnostics"]) {
    els[id] = new El(id === "tabs" ? "nav" : id === "diagnostics" ? "a" : "div", 358);
  }
  const tabDefs = [
    ["library", "Library"], ["shelves", "Shelves"], ["upload", "Upload"],
    ["saves", "Saves"], ["stats", "Stats"], ["more", "More"],
  ];
  for (const [id, label] of tabDefs) {
    const a = new El("a");
    a.dataset.tab = id;
    a.textContent = label;
    if (id === "saves") els["tab-saves"] = a;
    if (id === "more") els["tab-more"] = a;
    els.tabs.append(a);
  }
  const NOW = Math.floor(Date.now() / 1000);
  const weekBars = ["2026-11-14", "2026-11-15", "2026-11-16", "2026-11-17", "2026-11-18", "2026-11-19", "2026-11-20"]
    .map((first, i) => ({ first, secs: (i % 3) * 1800 + 600 }));
  const data = Object.assign({
    "/api/session": { signedIn: true, via: "tailscale", name: "player", csrf: "tok", info: { version: "0.6.0" } },
    "/api/library": {
      systems: [
        { id: "gba", name: "Game Boy Advance", stripe: "#4a7", games: 6, extensions: ["gba"] },
        { id: "snes", name: "Super Nintendo", stripe: "#c44", games: 5, extensions: ["sfc"] },
      ],
      shelfPictures: ["2026-11-19 19-42-11"], favorites: 2, noteMax: 80, shelfMax: 40, shelvesReady: true, shelves: [],
    },
    "/api/status": { playing: null, gameRunning: false },
    "/api/battery": { last: { charging: false, percent: 84 }, now: NOW, keep: 48 * 3600, gap: 600, samples: [] },
    "/api/album": {
      album: [{ id: "g1", game: "Golden Sun", stripe: "#4a7", file: "01.jpg", note: "Badge 4", at: NOW - 1800, bytes: 12000 }],
      shots: [{ id: "g1", game: "Golden Sun", stripe: "#4a7", at: "2026-11-18 21-14-05", bytes: 47000 }],
      shelf: [{ shelf: true, at: "2026-11-19 19-42-11", bytes: 180000 }],
      albumTotal: 1, shotsTotal: 1, shelfTotal: 1, albumOn: true,
    },
    "/api/update": {
      current: "0.6.0", available: "0.6.1", state: "available", checked: true, releaseBuild: true, busy: false, playing: false,
      size: 18 * 1024 * 1024, notes: "Polish fixes.",
    },
    "/api/saves/all": {
      saves: { count: 2, bytes: 65536, fits: true }, states: { count: 3, bytes: 928768, fits: true }, backups: 1,
    },
    "/api/saves?": {
      saves: [{ name: "Golden Sun.srm", bytes: 65536, modified: NOW - 1000, kind: "save" }],
      states: [{ name: "Golden Sun.pstate.auto", bytes: 317440, modified: NOW - 500, slot: "continue", n: 0 }],
      folder: false, bytes: 382976, max: {},
    },
    "/api/pockets": { enabled: true, now: NOW, pockets: [], recent: [], questions: [] },
    "/api/stats": {
      history: {
        counting_since: "2026-03-03",
        all_time: { secs: 150000, sessions: 120, carried_secs: 7200 },
        damaged: false,
        week: {
          label: "This week", first: "2026-11-14", last: "2026-11-20", secs: 17700, sessions: 9, days_played: 5, new_games: 1,
          current_streak: 3, longest_streak: { days: 3, from: "2026-11-18", to: "2026-11-20" },
          bars: weekBars,
          games: [{ id: "g1", name: "Golden Sun", system: "gba", secs: 10800, new: true }],
          systems: [{ system: "gba", secs: 10800 }, { system: "snes", secs: 6300 }],
          came_back: [], completed: [],
        },
        month: { label: "November 2026", first: "2026-11-01", last: "2026-11-20", secs: 17700, sessions: 9, days_played: 5, new_games: 1, current_streak: 3, longest_streak: null, bars: weekBars, games: [], systems: [], came_back: [], completed: [] },
        year: { label: "2026", first: "2026-01-01", last: "2026-11-20", secs: 17700, sessions: 9, days_played: 5, new_games: 1, current_streak: 3, longest_streak: null, bars: weekBars, games: [], systems: [], came_back: [], completed: [] },
        recent: [],
      },
      systems: [{ name: "Game Boy Advance", stripe: "#4a7", secs: 10800 }, { name: "Super Nintendo", stripe: "#c44", secs: 6300 }],
      totalSecs: 17700, sessions: 9, played: 2, games: [],
    },
  }, extraData || {});

  const reply = (status, json) => ({
    ok: status === 200, status,
    headers: { get: (k) => (k === "Content-Type" ? "application/json" : null) },
    json: async () => json,
  });

  const ctx = {
    console, URLSearchParams, Date, Math, Promise, Object, String, Number, Array, JSON, Intl, Error, Set, Boolean,
    encodeURIComponent, decodeURIComponent, Node,
    document: {
      documentElement: { lang: "en" },
      visibilityState: "visible",
      body: new El("body"),
      getElementById: (id) => els[id] || null,
      createElement: (tag) => new El(tag),
      createElementNS: (_ns, tag) => new El(tag),
      createTextNode: (s) => new Text(s),
      querySelectorAll: (sel) => {
        if (sel.startsWith("#tabs")) return els.tabs.querySelectorAll(sel.replace(/^#tabs\s*/, ""));
        if (sel.startsWith("#main")) return els.main.querySelectorAll(sel.replace(/^#main\s*/, ""));
        return [];
      },
      querySelector: (sel) => ctx.document.querySelectorAll(sel)[0] || null,
      addEventListener() {},
    },
    location: { hash: "#/library", pathname: "/", reload() {} },
    history: { replaceState() {}, back() {} },
    setTimeout: () => 0,
    clearTimeout() {},
    addEventListener() {},
    scrollTo() {},
    confirm: () => true,
    prompt: () => null,
    URL: { createObjectURL: () => "blob:" },
    fetch: async (p) => {
      if (p === "/api/texts") return reply(200, { lang, texts: TABLES[lang] });
      const key = Object.keys(data).sort((a, b) => b.length - a.length).find((k) => p.startsWith(k));
      if (!key) return reply(404, { error: "not found: " + p });
      return reply(200, data[key]);
    },
  };
  ctx.window = ctx;
  ctx.globalThis = ctx;
  vm.createContext(ctx);
  vm.runInContext(SAVES_JS, ctx);
  vm.runInContext(COVER_JS, ctx);
  vm.runInContext(APP_JS, ctx);
  vm.runInContext(MEDIA_JS, ctx);
  return { ctx, els };
}

async function polish() {
  const failures = [];
  const check = (cond, msg) => { if (!cond) failures.push(msg); };

  // 1. Mobile 390 px tab bar: no horizontal overflow/clipping, wraps cleanly so all 6 tabs stay visible in all 6 languages.
  const VIEWPORT = 390;
  const INNER_WIDTH = VIEWPORT - 32; // 16 px left + 16 px right body padding
  const rules390 = collectCssRules(APP_CSS + "\n" + MEDIA_CSS, VIEWPORT);
  const tabsCss = computedFor(rules390, ".tabs");
  const tabLinkCss = computedFor(rules390, ".tabs a");
  const tabWraps = tabsCss["flex-wrap"] === "wrap";
  const tabClips = ["auto", "scroll", "hidden"].includes(tabsCss["overflow-x"] || "");
  check(tabWraps, "390px .tabs must wrap (flex-wrap: wrap), got flex-wrap=" + (tabsCss["flex-wrap"] || "nowrap"));
  check(!tabClips, "390px .tabs must not clip/scroll horizontally, got overflow-x=" + (tabsCss["overflow-x"] || "visible"));

  const tabIds = [...INDEX_HTML.matchAll(/data-tab="([^"]+)"/g)].map((m) => m[1]);
  check(tabIds.length === 6, "expected 6 tabs in index.html, got " + tabIds.join(","));
  const TAB_EN = { library: "Library", shelves: "Shelves", upload: "Upload", saves: "Saves", stats: "Stats", more: "More" };
  const fontPx = parseFontPx(tabLinkCss["font-size"], 17);
  const padX = parsePaddingX(tabLinkCss["padding"]);
  const gapX = parseGapX(tabsCss["gap"]);

  for (const lang of LANGS) {
    let x = 0, rows = 1, maxRight = 0;
    for (const id of tabIds) {
      const label = tr(lang, TAB_EN[id]);
      const dotExtra = id === "more" ? 13 : 0;
      const w = Math.ceil(estimateTextWidth(label, fontPx) + padX + dotExtra);
      if (tabWraps && x > 0 && x + gapX + w > INNER_WIDTH) {
        x = 0;
        rows++;
      }
      const left = x > 0 ? x + gapX : 0;
      const right = left + w;
      if (right > maxRight) maxRight = right;
      check(
        left >= 0 && right <= INNER_WIDTH,
        `390px [${lang}] tab "${label}" cut off (left=${left}, right=${right} > ${INNER_WIDTH}px)`
      );
      x = right;
    }
    check(rows <= 2, `390px [${lang}] tabs take ${rows} rows (expected <= 2)`);
  }

  // 2. No triple update badge on #/more and #/updates (all 6 languages).
  const activeDotRule = computedFor(rules390, ".tabs a.on.has-update::after");
  check(
    activeDotRule["display"] === "none",
    "active More tab should hide its redundant update dot (.tabs a.on.has-update::after { display: none })"
  );

  for (const lang of LANGS) {
    const app = makeApp(lang);
    await app.ctx.start();
    await app.ctx.PocketMediaUpdate.refreshBadge();
    const pillText = tr(lang, "new: {s}", { s: "0.6.1" });

    // On #/library: More tab signals the update, and footer has the single update pill.
    check(app.els["tab-more"].classList.contains("has-update"), `[${lang}] #/library should mark More tab with has-update`);
    check(app.els.version.text.includes(pillText), `[${lang}] #/library footer should link to update (${pillText}), got "${app.els.version.text}"`);

    // On #/more: card shows pill ONCE; footer MUST NOT repeat it.
    app.ctx.location.hash = "#/more";
    await app.ctx.route();
    const moreMainCount = app.els.main.text.split(pillText).length - 1;
    const moreFootCount = app.els.version.text.split(pillText).length - 1;
    check(moreMainCount === 1, `[${lang}] #/more main should show "${pillText}" once, got ${moreMainCount}`);
    check(moreFootCount === 0, `[${lang}] #/more footer must not repeat "${pillText}", got "${app.els.version.text}"`);

    // On #/updates: headline shows version once; footer MUST NOT repeat the pill.
    app.ctx.location.hash = "#/updates";
    await app.ctx.route();
    const updFootCount = app.els.version.text.split(pillText).length - 1;
    check(updFootCount === 0, `[${lang}] #/updates footer must not repeat "${pillText}", got "${app.els.version.text}"`);

    // Back to #/stats: footer pill comes back once.
    app.ctx.location.hash = "#/stats";
    await app.ctx.route();
    check(app.els.version.text.includes(pillText), `[${lang}] #/stats footer should restore update link (${pillText}), got "${app.els.version.text}"`);
  }

  // 3. Unambiguous download labels in every language (never German "Laden" / "laden").
  for (const lang of LANGS) {
    const app = makeApp(lang);
    await app.ctx.start();

    app.ctx.location.hash = "#/photos";
    await app.ctx.route();
    const photoLinks = app.els.main.all().filter((e) => e.tag === "a" && "download" in e.attrs);
    check(photoLinks.length >= 3, `[${lang}] expected download links on #/photos, got ${photoLinks.length}`);
    for (const link of photoLinks) {
      const txt = link.text.trim();
      check(txt.length > 0, `[${lang}] empty download button on #/photos`);
      if (lang === "de") {
        check(txt !== "Laden" && !/\bladen\b/i.test(txt), `[de] ambiguous download label on #/photos: "${txt}"`);
      } else if (lang !== "en") {
        check(txt !== "Download file" && txt !== "Download", `[${lang}] untranslated download label on #/photos: "${txt}"`);
      }
    }

    const box = new El("section");
    await app.ctx.savesBlock("g1", box);
    const saveLinks = box.all().filter((e) => e.tag === "a" && "download" in e.attrs);
    check(saveLinks.length >= 2, `[${lang}] expected download links in savesBlock, got ${saveLinks.length}`);
    for (const link of saveLinks) {
      const txt = link.text.trim();
      if (lang === "de") {
        check(txt !== "Laden" && !/\bladen\b/i.test(txt), `[de] ambiguous download label on savesBlock: "${txt}"`);
      } else if (lang !== "en") {
        check(txt !== "Download file" && txt !== "Download", `[${lang}] untranslated download label on savesBlock: "${txt}"`);
      }
    }

    app.ctx.location.hash = "#/saves";
    await app.ctx.route();
    if (lang === "de") {
      const zipLinks = app.els.main.all().filter((e) => e.tag === "a" && (e.attrs.href || "").includes("/api/saves/zip"));
      for (const link of zipLinks) {
        check(!/\bladen\b/i.test(link.text), `[de] ambiguous ZIP button on #/saves: "${link.text}"`);
      }
    }
  }

  // 4. Stats week chart at 390 px: 7 unambiguous, pairwise distinct weekday labels in all 6 languages.
  for (const lang of LANGS) {
    const app = makeApp(lang);
    await app.ctx.start();
    app.ctx.location.hash = "#/stats/week";
    await app.ctx.route();
    const chartEl = app.els.main.all().find((e) => e.tag === "svg" && e.className.includes("chart"));
    check(Boolean(chartEl), `[${lang}] missing week chart SVG on #/stats/week`);
    if (chartEl) {
      const labels = chartEl.all()
        .filter((e) => e.tag === "text" && e.attrs["text-anchor"] === "middle")
        .map((e) => e.text.trim());
      check(labels.length === 7, `[${lang}] expected 7 weekday labels, got ${labels.length}: ${labels.join(", ")}`);
      const unique = new Set(labels);
      check(unique.size === 7, `[${lang}] ambiguous weekday labels (only ${unique.size}/7 unique): ${labels.join(" ")}`);
      for (const l of labels) {
        check(l.length >= 2 && l.length <= 4, `[${lang}] weekday label "${l}" should be 2-4 chars to stay clear and fit 390px`);
      }
    }
  }

  // 5. Stats mobile tile duration & system bar layout at 390 px.
  const tileBig = computedFor(rules390, ".tile-stat .big");
  check(
    tileBig["white-space"] === "nowrap",
    "390px .tile-stat .big should use white-space: nowrap so '4 h 55 min' never splits awkwardly"
  );
  const barTrack = computedFor(rules390, ".bar-row .track");
  check(
    (barTrack["grid-column"] || "").includes("1 / -1"),
    "390px .bar-row should stack the track full-width so long system names like 'Game Boy Advance' are not clipped"
  );

  if (failures.length) {
    console.error("web mobile polish FAILED (" + failures.length + "):\n - " + failures.join("\n - "));
    process.exit(1);
  }
  console.log("web mobile polish (390px, 6 languages): ok");
}

// --- the Lens builder in a real browser ------------------------------------------------------------------------------

const ORIGIN = "http://pocket.test";
const LENS_LANGS = ["en", "de", "es", "fr", "it", "ja", "ko", "pt", "vi", "zh"];
const ONCE = "b1946ac92492d2347c6235b4d261118";

// The twelve examples of the HTTP contract between lens.js and the Pocket, each a case of its own.
const SPORTS_OUT = [{ facet: "family", key: "sports", mark: "exclude" }, { facet: "family", key: "old", mark: "off" }];
const EXAMPLES = {
  1: { playing: null, gameRunning: false, screenscraperEnabled: true, lens: { gen: "k3f9a1-40", state: "indexing", waiting: true, shelvesRev: "k3f9a1-9" } },
  2: {
    gen: "k3f9a1-41", shelvesRev: "k3f9a1-9", lensOn: true, merge: false, shelfCount: 1, libraryTotal: 3,
    limits: { name: 40, key: 80, keyBytes: 320, marks: 256, shelves: 50, page: 60 },
    orders: [{ id: "name", label: "Name" }, { id: "last_played", label: "Last played first" }, { id: "play_time", label: "Most played first" }, { id: "rating", label: "Best rated first" }, { id: "year", label: "Oldest first" }, { id: "length", label: "Shortest first" }],
    facets: [{ id: "system", label: "System", values: [{ key: "gba", label: "GBA" }] }, { id: "family", label: "Family", values: [{ key: "racing", label: "Racing" }, { key: "sports", label: "Sports" }] }],
    shelf: { ref: "k3f9a1.17.4", name: "GBA", shownName: "GBA", order: "name", pinned: true, marks: [{ facet: "system", key: "gba", mark: "include" }], missing: [{ facet: "family", key: "old", mark: "exclude" }] },
  },
  3: { gen: "k3f9a1-41", ref: "k3f9a1.17.4", facet: "family", set: SPORTS_OUT },
  4: { gen: "k3f9a1-41", facet: "family", total: 2, suggestedName: "GBA · not Sports", facets: [{ id: "system", live: true }, { id: "family", live: true }], order: ["racing", "sports"], live: 2, counts: [2, 0], taken: [0, 1] },
  5: { gen: "k3f9a1-41", ref: "k3f9a1.17.4", facet: "family", set: SPORTS_OUT, order: "name", offset: 2 },
  6: { gen: "k3f9a1-41", title: "GBA · not Sports", total: 2, offset: 2, games: [] },
  7: { id: "0123456789abcdef", name: "Example", system: "gba", systemName: "Game Boy Advance", stripe: "#334455", cover: false, coverRevision: null, coverCustom: false, favorite: false, status: "not_started", sessions: 0, secs: 0, lastPlayed: 0, stickers: [], rating: 0 },
  8: { gen: "k3f9a1-41", once: ONCE + "4", new: true, set: [{ facet: "system", key: "gba", mark: "include" }, { facet: "family", key: "sports", mark: "exclude" }], name: "GBA · not Sports", order: "name", pinned: true, turnOnLens: false },
  9: { ok: true, ref: "k3f9a1.18.1", gen: "k3f9a1-41" },
  10: { gen: "k3f9a1-41", once: ONCE + "5", ref: "k3f9a1.17.4", set: [{ facet: "family", key: "sports", mark: "exclude" }], pinned: false },
  11: { ok: true, ref: "k3f9a1.17.5", gen: "k3f9a1-41" },
  12: { gen: "k3f9a1-41", once: ONCE + "4" },
};
const copy = (x) => JSON.parse(JSON.stringify(x));
const fault = (status, code, error, more) => ({ status, json: { error, ...(code ? { code } : {}), ...more } });

/// A stand-in of the Pocket: it keeps shelves, counts over its games and refuses what the contract refuses.
class Pocket {
  constructor(over) {
    this.run = "k3f9a1";
    this.gen = 41;
    this.rev = 9;
    this.state = "ready";
    this.waiting = false;
    this.lensOn = true;
    this.lang = "en";
    this.uploads = true;
    this.facets = copy(EXAMPLES[2].facets);
    // Two racing games and a sports game.
    this.games = ["racing", "racing", "sports"].map((family, i) => ({ row: this.row(i), tags: { system: ["gba"], family: [family] } }));
    this.shelves = [{ id: 17, rev: 4, name: "GBA", order: "name", pinned: true, marks: [...copy(EXAMPLES[2].shelf.marks), ...copy(EXAMPLES[2].shelf.missing)] }];
    this.nextId = 18;
    this.answered = new Map(); // once -> the answer, null when only spent
    this.written = 0;
    Object.assign(this, over);
  }
  row(i) { return { ...EXAMPLES[7], id: (0x0123456789abcdefn + BigInt(i)).toString(16).padStart(16, "0"), name: i ? "Example " + (i + 1) : "Example" }; }
  many(n) { this.games = Array.from({ length: n }, (_, i) => ({ row: this.row(i), tags: { system: ["gba"], family: ["racing"] } })); return this; }
  get genText() { return this.run + "-" + this.gen; }
  get shelvesRev() { return this.run + "-" + this.rev; }
  ref(s) { return [this.run, s.id, s.rev].join("."); }
  knows(facet, key) { return this.facets.some((f) => f.id === facet && f.values.some((v) => v.key === key)); }

  find(ref) {
    const [run, id, rev] = String(ref).split(".");
    if (run !== this.run || !rev) throw fault(409, "reload", "Reload this page.");
    const s = this.shelves.find((x) => x.id === Number(id));
    if (!s) throw fault(409, "gone", "This shelf is no longer there.");
    if (s.rev !== Number(rev)) throw fault(409, "changed", "This shelf changed on the Pocket.");
    return s;
  }
  ready() {
    if (this.state === "playing") throw fault(503, "playing", "A game is running.", { playing: true });
    if (this.state === "restoring") throw fault(503, "restoring", "A backup is being restored.");
    if (this.state === "indexing") throw fault(503, "indexing", "Curator is reading the library.", { waiting: this.waiting });
  }
  fields(body, need, may) {
    for (const k of need) if (!(k in body)) throw fault(400, "invalid", "missing " + k);
    for (const k of Object.keys(body)) if (!need.includes(k) && !may.includes(k)) throw fault(400, "invalid", "unknown " + k);
  }
  current(body) { if (body.gen !== this.genText) throw fault(409, "gen", "The library changed."); }

  marks(body, forNew) {
    const all = new Map((body.ref !== undefined ? this.find(body.ref).marks : []).map((m) => [m.facet + "\n" + m.key, m]));
    if (!Array.isArray(body.set) || body.set.length > 256) throw fault(400, "invalid", "set");
    const seen = new Set();
    for (const m of body.set) {
      const k = m.facet + "\n" + m.key;
      const shown = this.facets.some((f) => f.id === m.facet);
      if (Object.keys(m).sort().join() !== "facet,key,mark" || !["include", "exclude", "off"].includes(m.mark) || seen.has(k)
        || (!shown && m.mark !== "off") || (forNew && m.mark === "off")) throw fault(400, "invalid", "mark");
      seen.add(k);
      if (m.mark === "off") all.delete(k); else all.set(k, copy(m));
    }
    return [...all.values()];
  }
  matches(marks, games = this.games) {
    const by = {};
    for (const m of marks) ((by[m.facet] ||= { include: [], exclude: [] })[m.mark]).push(m.key);
    return games.filter((g) => Object.entries(by).every(([f, w]) => {
      const has = (k) => (g.tags[f] || []).includes(k);
      return (!w.include.length || w.include.some(has)) && !w.exclude.some(has);
    }));
  }
  title(marks) {
    const label = (m) => { const v = (this.facets.find((f) => f.id === m.facet) || { values: [] }).values.find((x) => x.key === m.key); return v ? v.label : null; };
    const shown = marks.filter(label);
    return [...shown.filter((m) => m.mark === "include").map(label), ...shown.filter((m) => m.mark === "exclude").map((m) => "not " + label(m))].join(" · ");
  }
  count(facet, marks) {
    const f = this.facets.find((x) => x.id === facet);
    if (!f) return { order: [], live: 0, counts: [], taken: [] };
    const free = marks.filter((m) => !(m.facet === facet && m.mark === "include"));
    const rows = f.values.map(({ key }) => {
      const has = (g) => (g.tags[facet] || []).includes(key);
      const out = marks.some((m) => m.facet === facet && m.key === key && m.mark === "exclude");
      return { key, marked: marks.some((m) => m.facet === facet && m.key === key), count: this.matches(free).filter(has).length,
        taken: out ? this.matches(marks.filter((m) => !(m.facet === facet && m.key === key))).filter(has).length : 0 };
    });
    const top = rows.filter((r) => r.count || r.marked);
    const all = [...top, ...rows.filter((r) => !top.includes(r))];
    return { order: all.map((r) => r.key), live: top.length, counts: all.map((r) => r.count), taken: all.map((r) => r.taken) };
  }

  shelf(body) {
    if (typeof body.gen !== "string" || !/^[0-9a-f]{32}$/.test(body.once || "")) throw fault(400, "invalid", "gen, once");
    if (body.gen.split("-")[0] !== this.run) throw fault(409, "reload", "Reload this page.");
    if (this.answered.has(body.once)) throw this.answered.get(body.once) || fault(409, "spent", "Already answered.");
    let answer;
    try {
      this.ready();
      this.current(body);
      if (!("new" in body) && !("ref" in body)) throw fault(409, "reload", "Reload this page.");
      if ("new" in body) this.fields(body, ["gen", "once", "new", "set", "name"], ["order", "pinned", "turnOnLens"]);
      else this.fields(body, ["gen", "once", "ref"], ["set", "name", "order", "pinned", "turnOnLens"]);
      if ("new" in body && body.new !== true) throw fault(400, "invalid", "new");
      const was = body.ref !== undefined ? this.find(body.ref) : null;
      const marks = this.marks({ set: [], ...body }, !was);
      const name = body.name !== undefined ? body.name : was.name;
      if (!name || name !== name.trim() || [...name].length > 40) throw fault(400, "invalid", "name");
      if (this.shelves.some((s) => s !== was && s.name === name)) throw fault(409, "name_taken", "There is a shelf of this name.");
      if (!was && this.shelves.length >= 50) throw fault(409, "full", "50 shelves.");
      if (!this.lensOn && !body.turnOnLens) throw fault(409, "lens_off", "Lens is off.");
      if (this.cardFails) throw fault(500, "card", "The card could not be written.");
      const s = was || { id: this.nextId++, rev: 0, order: "name", pinned: true };
      Object.assign(s, { rev: s.rev + 1, name, marks, order: body.order || s.order, pinned: body.pinned === undefined ? s.pinned : body.pinned });
      if (!was) this.shelves.push(s);
      this.lensOn = true;
      this.written++;
      this.rev++;
      answer = { status: 200, json: { ok: true, ref: this.ref(s), gen: this.genText } };
    } catch (e) {
      if (!e.json) throw e;
      answer = e;
    }
    this.answered.set(body.once, answer);
    return answer;
  }
  saved(body) {
    this.fields(body, ["gen", "once"], []);
    if (body.gen.split("-")[0] !== this.run) return { state: "restarted" };
    if (!this.answered.has(body.once)) { this.answered.set(body.once, null); return { state: "not_saved" }; }
    const a = this.answered.get(body.once);
    if (!a) return { state: "spent" };
    return a.status === 200 ? { state: "saved", ref: a.json.ref, gen: a.json.gen } : { state: "refused", code: a.json.code };
  }
  status() { return { playing: null, gameRunning: this.state === "playing", screenscraperEnabled: true, lens: { gen: this.genText, state: this.state, waiting: this.waiting, shelvesRev: this.shelvesRev } }; }

  /// The answer to a request, by its method and its whole path. No answer for anything the contract does not name.
  answer(method, path, query, body) {
    const ok = (json) => ({ status: 200, json });
    try {
      switch (method + " " + path) {
        case "GET /api/texts": return ok({ lang: this.lang, texts: this.lang === "en" ? {} : loadTsv(this.lang) });
        case "GET /api/session": return ok({ signedIn: true, via: "paired", name: "Phone", csrf: "token", info: { version: "1.1.0", playing: false } });
        case "GET /api/status": return ok(this.status());
        case "GET /api/battery": return ok({ last: { charging: false, percent: 84 }, now: 0, keep: 172800, gap: 600, samples: [] });
        case "GET /api/update": return ok({ current: "1.1.0", available: null, state: "current", checked: true, releaseBuild: true, busy: false, playing: false });
        case "GET /api/library": return ok({
          systems: this.games.length ? [{ id: "gba", name: "Game Boy Advance", stripe: "#334455", games: this.games.length, extensions: ["gba"] }] : [],
          shelfPictures: [], favorites: 0, noteMax: 80, shelfMax: 40, shelvesReady: true, shelvesRev: this.shelvesRev,
          shelves: this.shelves.map((s) => ({ ref: this.ref(s), name: s.name, shownName: s.name, pinned: s.pinned, order: s.order })),
        });
        case "GET /api/lens": {
          this.ready();
          const s = query.has("shelf") ? this.find(query.get("shelf")) : null;
          const known = (m) => this.knows(m.facet, m.key);
          return ok({
            ...copy(EXAMPLES[2]), gen: this.genText, shelvesRev: this.shelvesRev, lensOn: this.lensOn, shelfCount: this.shelves.length, libraryTotal: this.games.length, facets: this.games.length ? this.facets : [],
            shelf: s && { ref: this.ref(s), name: s.name, shownName: s.name, order: s.order, pinned: s.pinned, marks: s.marks.filter(known), missing: s.marks.filter((m) => !known(m)) },
          });
        }
        case "POST /api/lens/query": {
          this.ready();
          this.fields(body, ["gen", "facet", "set"], ["ref"]);
          this.current(body);
          const marks = this.marks(body);
          return ok({ gen: this.genText, facet: body.facet, total: this.matches(marks).length, suggestedName: this.title(marks), facets: this.facets.map((f) => ({ id: f.id, live: this.count(f.id, marks).counts.some(Boolean) })), ...this.count(body.facet, marks) });
        }
        case "POST /api/lens/games": {
          this.ready();
          this.fields(body, ["gen", "facet", "set", "order", "offset"], ["ref"]);
          this.current(body);
          const marks = this.marks(body), rows = this.matches(marks).map((g) => g.row);
          if (body.order !== "name") rows.reverse();
          if (!Number.isInteger(body.offset) || body.offset < 0 || body.offset > rows.length) throw fault(400, "invalid", "offset");
          return ok({ gen: this.genText, title: this.title(marks), total: rows.length, offset: body.offset, games: rows.slice(body.offset, body.offset + 60) });
        }
        case "POST /api/lens/shelf": return this.shelf(body);
        case "POST /api/lens/saved": return ok(this.saved(body));
        default: return null;
      }
    } catch (e) {
      if (e.json) return e;
      throw e;
    }
  }
}

// What index.html and app.js do for the builder once it is part of them, for the page as it is today: its address, the
// Pocket's state and its end. It asks the Pocket for real; every count and every refusal comes over the network.
const LENS_START = `"use strict";
(function () {
  const ask = async (path, opts) => {
    const o = { credentials: "same-origin", headers: {}, ...opts };
    if (o.method === "POST") {
      o.headers = { "X-CSRF-Token": S.csrf || "", "Content-Type": "application/json" };
      o.body = JSON.stringify(o.json);
    }
    let r;
    try { r = await fetch(path, o); } catch (e) { throw new Error(t("The Pocket did not answer. Try again in a moment.")); }
    let body = null;
    if ((r.headers.get("Content-Type") || "").startsWith("application/json")) body = await r.json();
    if (r.ok) return body;
    const more = body || {};
    throw Object.assign(new Error(more.error || t("Something went wrong ({n}).", { n: r.status })),
      { status: r.status, code: more.code, waiting: more.waiting, playing: more.playing, retryAfter: Number(r.headers.get("Retry-After")) || 0 });
  };
  PocketLens.use(ask);
  const others = window.route, api = window.api;
  window.route = async () => {
    const at = /^#\\/lens(?:\\/([^?]*))?$/.exec(location.hash);
    if (!at) { PocketLens.leave(); return others(); }
    tab("shelves");
    return PocketLens.open(at[1] ? decodeURIComponent(at[1]) : null);
  };
  window.api = async (path, opts) => {
    const r = await api(path, opts);
    if (path === "/api/status") PocketLens.status(r.lens, r.gameRunning);
    return r;
  };
})();
`;

/// The headers of every response, as the server sends them (src/web/http.rs).
function servedHeaders() {
  const src = fs.readFileSync(path.join(ROOT, "src", "web", "http.rs"), "utf8");
  const block = /SECURITY_HEADERS[^=]*= &\[([\s\S]*?)\n\];/.exec(src)[1].replace(/\\\n\s*/g, "");
  const all = Object.fromEntries([...block.matchAll(/\(\s*"([^"]+)",\s*"([^"]+)",?\s*\)/g)].map((m) => [m[1], m[2]]));
  assert.ok(/script-src 'self'/.test(all["Content-Security-Policy"]), "the page's own CSP is served");
  return all;
}

async function lensInBrowser(mode, only) {
  assert.ok(process.env.PLAYWRIGHT, "PLAYWRIGHT names playwright/index.mjs");
  const { chromium } = await import(process.env.PLAYWRIGHT);
  const read = (...at) => fs.readFileSync(path.join(...at));
  let html = INDEX_HTML.replaceAll("{{v}}", "1.1.0");
  if (mode === "mock") {
    assert.ok(!html.includes("/lens.js"), "index.html has the builder now: use --lens=page");
    html = html.replace("</head>", '<link rel="stylesheet" href="/lens.css?v=1.1.0">\n<script src="/lens.js?v=1.1.0" defer></script>\n<script src="/lens-start.js" defer></script>\n</head>');
  } else assert.ok(html.includes("/lens.js"), "--lens=page needs index.html to load lens.js; it does not yet");
  const TYPES = { ".js": "text/javascript; charset=utf-8", ".css": "text/css; charset=utf-8", ".svg": "image/svg+xml", ".webmanifest": "application/manifest+json" };
  const files = { "/": ["text/html; charset=utf-8", html] };
  for (const [, name] of html.matchAll(/(?:src|href)="\/([\w.-]+)(?:\?[^"]*)?"/g)) {
    files["/" + name] = [TYPES[path.extname(name)], name === "lens-start.js" ? LENS_START : read(PAGE, name)];
  }
  files["/fonts/body.ttf"] = ["font/ttf", read(ROOT, "assets", "fonts", "Barlow-Medium.ttf")];
  files["/fonts/title.ttf"] = ["font/ttf", read(ROOT, "assets", "fonts", "BarlowCondensed-SemiBold.ttf")];
  const headers = servedHeaders();

  const proof = path.resolve(process.env.LENS_PROOF || path.join(require("os").tmpdir(), "lens-" + process.pid));
  const browser = await chromium.launch({ headless: true });
  const routes = new Map(), looks = new Set(), done = [], failed = [], pictures = [];

  /// A tab with the page open. `pocket` may serve several tabs.
  async function open(pocket, hash, o = {}) {
    const context = o.context || await browser.newContext({ viewport: { width: o.width || 360, height: o.height || 740 }, colorScheme: o.scheme || "dark", deviceScaleFactor: o.scale || 1, hasTouch: Boolean(o.touch), locale: "en-GB" });
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    const tab = { page, context, pocket, log: [], wrong: [], hooks: [] };
    // How many of the builder's questions are open at once, counted where they are asked. A stopped one is over at once.
    await page.addInitScript(() => {
      const real = window.fetch;
      let now = 0;
      window.mostAsked = 0;
      window.fetch = (at, o) => {
        const answer = real(at, o);
        if (/^\/api\/lens(\/query|\/games)?(\?|$)/.test(at)) {
          let open = true;
          const end = () => { if (open) now--; open = false; };
          window.mostAsked = Math.max(window.mostAsked, ++now);
          if (o.signal) o.signal.addEventListener("abort", end);
          answer.then(end, end);
        }
        return answer;
      };
    });
    page.on("pageerror", (e) => tab.wrong.push("page error: " + e.message));
    page.on("console", (m) => { if (/Content Security Policy|Refused to/i.test(m.text())) tab.wrong.push("CSP: " + m.text()); });
    await page.route("**/*", async (route) => {
      const req = route.request(), url = new URL(req.url()), method = req.method();
      const at = method + " " + url.pathname;
      const give = (status, type, body, more) => route.fulfill({ status, headers: { ...headers, "Content-Type": type, "Cache-Control": "no-store", ...more }, body }).catch(() => {});
      if (url.origin !== ORIGIN) { tab.wrong.push("left the Pocket: " + req.url()); return route.abort(); }
      if (method === "GET" && files[url.pathname]) return give(200, ...files[url.pathname]);
      routes.set(at, (routes.get(at) || 0) + 1);
      let body;
      if (method === "POST") {
        body = JSON.parse(req.postData());
        if (req.headers()["x-csrf-token"] !== "token" || req.headers()["content-type"] !== "application/json") tab.wrong.push(at + " without its token or type");
      }
      const entry = { at, query: url.search, body };
      tab.log.push(entry);
      const i = tab.hooks.findIndex((k) => k.at === at);
      const hook = i >= 0 ? tab.hooks[i] : null;
      if (hook && !hook.always) tab.hooks.splice(i, 1);
      // `before` runs ahead of the Pocket's answer, `instead` replaces it, `after` changes or loses one already given.
      if (hook && hook.before) await hook.before();
      let a = hook && hook.instead ? hook.instead(body) : pocket.answer(method, url.pathname, url.searchParams, body);
      if (!a) { tab.wrong.push("not expected: " + at + url.search); return give(404, "application/json", '{"error":"not found"}'); }
      if (hook && hook.after) a = await hook.after(a);
      entry.answer = a.json;
      if (a.lost) return route.abort("connectionreset").catch(() => {});
      return give(a.status, "application/json; charset=utf-8", a.raw !== undefined ? a.raw : JSON.stringify(a.json), a.headers);
    });
    tab.on = (at, hook) => tab.hooks.push({ at, ...hook });
    tab.sent = (at) => tab.log.filter((e) => e.at === at);
    tab.saves = () => tab.sent("POST /api/lens/shelf").map((e) => e.body);
    tab.checks = () => tab.sent("POST /api/lens/saved").map((e) => e.body);
    tab.button = (name) => page.locator(".lens").getByRole("button", { name, exact: typeof name === "string" });
    tab.count = page.locator(".lens-count");
    tab.message = page.locator(".lens-message");
    tab.save = page.locator(".lens-bar .primary").last();
    tab.name = page.getByLabel("Name", { exact: true });
    tab.focus = () => page.evaluate(() => document.activeElement.getAttribute("aria-label") || document.activeElement.textContent || document.activeElement.id);
    tab.total = (n) => until(async () => (await tab.count.textContent()) === (n === 1 ? "1 game" : n + " games") && !(await page.locator(".lens-count.stale").count()), () => tab.count.textContent().then((s) => `${n} games, not "${s}"`));
    tab.says = (part) => until(async () => (await tab.message.isVisible()) && (await tab.message.textContent()).includes(part), () => tab.message.textContent().then((s) => `the message "${part}", not "${s}"`));
    tab.lit = (name, on) => until(async () => (await tab.button(name).getAttribute("aria-pressed")) === String(on), () => name + " pressed: " + on);
    tab.poll = () => page.evaluate(() => { document.dispatchEvent(new Event("visibilitychange")); });
    tab.go = (to) => page.evaluate((x) => { location.hash = x; }, to);
    tab.free = async (on) => until(async () => (await tab.save.getAttribute("aria-disabled")) === String(!on), () => "saving is " + (on ? "free" : "locked"));
    tab.shoot = async (name) => {
      const file = path.join(proof, name + ".jpg");
      fs.mkdirSync(proof, { recursive: true });
      await page.screenshot({ path: file, type: "jpeg", quality: 75 });
      pictures.push(file);
    };
    own.getStore().push(tab);
    await page.goto(ORIGIN + "/" + (hash || "#/lens"));
    if (o.wait !== false) await page.locator(".lens-count").filter({ hasText: /./ }).waitFor();
    return tab;
  }
  async function until(test, what) {
    const end = Date.now() + 5000;
    for (;;) {
      if (await test()) return;
      if (Date.now() > end) assert.fail("expected " + (await what()));
      await new Promise((r) => setTimeout(r, 20));
    }
  }
  const settle = (ms = 150) => new Promise((r) => setTimeout(r, ms));
  const gate = () => { let let_; const p = new Promise((r) => { let_ = r; }); return { p, open: let_ }; };
  const last = (list) => list[list.length - 1];
  // The cases run beside each other, each with tabs and a Pocket of its own.
  const own = new (require("async_hooks").AsyncLocalStorage)(), cases = [];
  const check = (name, run) => { if (!only || name.includes(only)) cases.push([name, run]); };
  async function runCase(name, run) {
    const opened = [];
    try {
      await own.run(opened, run);
      for (const t of opened) {
        assert.deepStrictEqual(t.wrong, [], "nothing the page may not do");
        const most = await t.page.evaluate(() => window.mostAsked);
        assert.ok(most <= 1, "one question of the builder at a time, not " + most);
      }
      done.push(name);
      console.log("  ok    " + name);
    } catch (e) {
      failed.push(name);
      console.log("  RED   " + name + "\n        " + String(e.message).split("\n").slice(0, 14).join("\n        "));
      for (const t of opened) if (t.wrong.length) console.log("        " + t.wrong.join("\n        "));
    }
    for (const c of new Set(opened.map((t) => t.context))) await c.close();
  }

  // The new shelf of example 8, up to the press on Save.
  async function racing(tab) {
    await tab.button(/^System/).click();
    await tab.button("Include GBA").click();
    await tab.button(/^Family/).click();
    await tab.button("Exclude Sports").click();
    await tab.total(2);
  }
  const once = (b) => { assert.match(b.once, /^[0-9a-f]{32}$/); return b.once; };
  const without = ({ once: _, ...b }) => b;

  // --- the contract ---

  check("the stand-in answers as the twelve examples say", async () => {
    const p = new Pocket();
    const a = (method, at, body, q) => p.answer(method, at, new URLSearchParams(q), body).json;
    assert.deepStrictEqual(a("GET", "/api/lens", undefined, "shelf=k3f9a1.17.4"), EXAMPLES[2]);
    assert.strictEqual(a("GET", "/api/lens").shelf, null);
    assert.deepStrictEqual(a("POST", "/api/lens/query", EXAMPLES[3]), EXAMPLES[4]);
    assert.deepStrictEqual(a("POST", "/api/lens/games", EXAMPLES[5]), EXAMPLES[6]);
    assert.deepStrictEqual(a("POST", "/api/lens/games", { ...EXAMPLES[5], offset: 0 }).games[0], EXAMPLES[7]);
    assert.deepStrictEqual(a("POST", "/api/lens/shelf", EXAMPLES[8]), EXAMPLES[9]);
    assert.deepStrictEqual(a("POST", "/api/lens/shelf", EXAMPLES[10]), EXAMPLES[11]);
    assert.deepStrictEqual(a("POST", "/api/lens/saved", EXAMPLES[12]), { state: "saved", ref: "k3f9a1.18.1", gen: "k3f9a1-41" });
    assert.deepStrictEqual(new Pocket({ gen: 40, state: "indexing", waiting: true }).answer("GET", "/api/status").json, EXAMPLES[1]);
    assert.strictEqual(p.written, 2);
  });

  // --- choosing ---

  check("a new shelf: include, exclude, take back, and the number follows", async () => {
    const t = await open(new Pocket());
    await t.total(3);
    await t.button(/^System/).click();
    await t.button("Include GBA").click();
    await t.lit("Include GBA", true);
    await t.total(3);
    await t.button(/^Family/).click();
    await t.button("Include Sports").click();
    await t.total(1);
    await t.lit("Include Sports", true);
    await t.lit("Exclude Sports", false);
    await t.button("Exclude Sports").click();
    await t.total(2);
    await t.lit("Include Sports", false);
    await t.lit("Exclude Sports", true);
    const n = (name) => t.page.locator(".lens-row", { hasText: name }).locator(".lens-n").textContent();
    assert.strictEqual(await n("Sports"), "\u22121");
    assert.strictEqual(await n("Racing"), "2");
    assert.deepStrictEqual(last(t.sent("POST /api/lens/query")).body, { gen: "k3f9a1-41", facet: "family", set: EXAMPLES[8].set });
    assert.deepStrictEqual(await t.page.locator(".lens-chip-name").allTextContents(), ["GBA", "not Sports"]);
    await t.button("Exclude Sports").click();
    await t.total(3);
    assert.strictEqual(await n("Sports"), "1");
    await t.button("Exclude Sports").click();
    await t.total(2);
    // By its chip, too; a chip's key leaves the focus on the next one.
    await t.button("Remove GBA").click();
    await t.total(2);
    assert.strictEqual(await t.focus(), "Remove not Sports");
    await t.button("Remove not Sports").click();
    await t.total(3);
    assert.deepStrictEqual(last(t.sent("POST /api/lens/query")).body.set, []);
  });

  check("an excluded filter without games shows no minus", async () => {
    const p = new Pocket();
    p.facets[1].values.push({ key: "puzzle", label: "Puzzle" });
    const t = await open(p);
    await t.button(/^Family/).click();
    await t.button("Exclude Puzzle").click();
    await t.lit("Exclude Puzzle", true);
    await t.total(3);
    assert.strictEqual(await t.page.locator(".lens-row", { hasText: "Puzzle" }).locator(".lens-n").textContent(), "0");
  });

  check("a shelf that exists sends only what changed, a missing filter can go", async () => {
    const t = await open(new Pocket(), "#/lens/k3f9a1.17.4");
    assert.strictEqual(t.sent("GET /api/lens")[0].query, "?shelf=k3f9a1.17.4");
    await t.total(3);
    assert.deepStrictEqual(t.sent("POST /api/lens/query")[0].body, { gen: "k3f9a1-41", ref: "k3f9a1.17.4", facet: null, set: [] });
    assert.strictEqual(await t.page.locator(".lens-chip.missing").textContent(), "not old");
    await t.button(/^Family/).click();
    await t.button("Exclude Sports").click();
    await t.total(2);
    await t.button("Remove not old").click();
    await until(() => last(t.sent("POST /api/lens/query")).body.set.length === 2, () => "both changes");
    await t.total(2);
    assert.deepStrictEqual(last(t.sent("POST /api/lens/query")).body, EXAMPLES[3]);
    assert.deepStrictEqual(last(t.sent("POST /api/lens/query")).answer, EXAMPLES[4]);
    // Back at what the shelf has, nothing is left to send.
    await t.button("Undo changes").click();
    await until(() => last(t.sent("POST /api/lens/query")).body.set.length === 0, () => "no change");
    await t.total(3);
    await t.button("Remove GBA").click();
    await until(() => last(t.sent("POST /api/lens/query")).body.set.length === 1, () => "GBA off");
    assert.deepStrictEqual(last(t.sent("POST /api/lens/query")).body.set, [{ facet: "system", key: "gba", mark: "off" }]);
    await t.button(/^System/).click();
    await t.button("Include GBA").click();
    await until(() => last(t.sent("POST /api/lens/query")).body.set.length === 0, () => "GBA as it was");
    assert.strictEqual(t.saves().length, 0);
  });

  // --- slow answers ---

  check("quick taps on a slow Pocket: one question at a time, only the newest follows", async () => {
    const t = await open(new Pocket());
    await t.button(/^Family/).click();
    await t.button("Exclude Sports").waitFor();
    await t.total(3);
    const before = t.sent("POST /api/lens/query").length, slow = gate();
    t.on("POST /api/lens/query", { after: async (a) => { await slow.p; return a; } });
    await t.button("Include Sports").click();
    await t.button("Exclude Sports").click();
    await t.button("Exclude Racing").click();
    await t.button("Exclude Racing").click();
    await settle();
    assert.strictEqual(t.sent("POST /api/lens/query").length, before + 1);
    assert.strictEqual(await t.focus(), "Exclude Racing");
    slow.open();
    await t.total(2);
    assert.strictEqual(t.sent("POST /api/lens/query").length, before + 2);
    assert.deepStrictEqual(last(t.sent("POST /api/lens/query")).body.set, [{ facet: "family", key: "sports", mark: "exclude" }]);
    assert.strictEqual(await t.focus(), "Exclude Racing");
  });

  check("the count of older filters is never shown", async () => {
    const t = await open(new Pocket());
    await t.button(/^Family/).click();
    await t.button("Include Sports").waitFor();
    await t.total(3);
    const first = gate(), second = gate(), seen = [];
    t.on("POST /api/lens/query", { after: async (a) => { await first.p; return a; } });
    t.on("POST /api/lens/query", { after: async (a) => { await second.p; return a; } });
    await t.button("Include Sports").click(); // 1 game
    await t.button("Include Sports").click(); // 3 again
    await t.button("Exclude Sports").click(); // 2 games
    first.open();
    await settle();
    seen.push(await t.count.textContent());
    assert.ok(await t.page.locator(".lens-count.stale").count(), "the number is marked as an older one");
    second.open();
    await t.total(2);
    assert.deepStrictEqual(seen, ["3 games"]);
  });

  check("rows stay in their places while a group is open, numbers go by key", async () => {
    const p = new Pocket();
    const t = await open(p);
    await t.button(/^Family/).click();
    await t.button("Include Racing").waitFor();
    const names = () => t.page.locator(".lens-row-name").allTextContents();
    assert.deepStrictEqual(await names(), ["Racing", "Sports"]);
    const turn = (a) => ({ ...a, json: { ...a.json, order: [...a.json.order].reverse(), counts: [...a.json.counts].reverse(), taken: [...a.json.taken].reverse() } });
    t.on("POST /api/lens/query", { after: turn, always: true });
    await t.button("Exclude Sports").click();
    await t.total(2);
    assert.deepStrictEqual(await names(), ["Racing", "Sports"]);
    assert.deepStrictEqual(await t.page.locator(".lens-n").allTextContents(), ["2", "\u22121"]);
    assert.strictEqual(await t.focus(), "Exclude Sports");
    // Opened again, the group is sorted anew.
    await t.button(/^Family/).click();
    await t.button(/^Family/).click();
    await t.button("Include Racing").waitFor();
    assert.deepStrictEqual(await names(), ["Sports", "Racing"]);
  });

  check("a typed name stays, an untouched one follows the filters", async () => {
    const t = await open(new Pocket());
    await racing(t);
    assert.strictEqual(await t.name.inputValue(), "GBA · not Sports");
    const slow = gate();
    t.on("POST /api/lens/query", { after: async (a) => { await slow.p; return a; } });
    await t.button("Exclude Sports").click();
    await t.name.fill("My races");
    slow.open();
    await t.total(3);
    assert.strictEqual(await t.name.inputValue(), "My races");
    await t.button("Use “GBA”").click();
    assert.strictEqual(await t.name.inputValue(), "GBA");
    await t.button("Exclude Sports").click();
    await until(async () => (await t.name.inputValue()) === "GBA · not Sports", () => "the name follows again");
  });

  check("an answer for a view already left changes nothing", async () => {
    const p = new Pocket();
    const t = await open(p);
    await t.button(/^Family/).click();
    await t.button("Include Sports").waitFor();
    await t.total(3);
    const slow = gate();
    t.on("POST /api/lens/query", { after: async (a) => { await slow.p; return { ...a, json: { ...a.json, total: 99, suggestedName: "Late" } }; } });
    await t.button("Include Sports").click();
    await t.go("#/lens/k3f9a1.17.4");
    await until(async () => (await t.page.locator(".lens-title").textContent()) === "GBA", () => "the other shelf");
    slow.open();
    await t.total(3);
    await settle();
    assert.strictEqual(await t.count.textContent(), "3 games");
    assert.strictEqual(await t.name.inputValue(), "GBA");
    // The first draft is still there.
    await t.go("#/lens");
    await until(async () => (await t.page.locator(".lens-title").textContent()) === "New smart shelf", () => "the new shelf");
    await t.total(1);
    assert.deepStrictEqual(await t.page.locator(".lens-chip-name").allTextContents(), ["Sports"]);
  });

  // --- the games ---

  for (const n of [0, 60, 61, 121]) {
    check("show " + n + " games, sixty at a time", async () => {
      const p = new Pocket().many(n || 3);
      p.facets[1].values.push({ key: "puzzle", label: "Puzzle" });
      const t = await open(p);
      if (!n) {
        await t.button(/^Family/).click();
        await t.button("Include Puzzle").click();
      }
      await t.total(n);
      await t.button("Show").click();
      const rows = t.page.locator(".lens-games .spine");
      const offsets = Array.from({ length: Math.ceil(n / 60) }, (_, i) => i * 60);
      for (const o of offsets) {
        await until(async () => (await rows.count()) === Math.min(n, o + 60), () => rows.count().then((c) => Math.min(n, o + 60) + " rows, not " + c));
        if (o + 60 < n) await t.page.locator(".lens-games").getByRole("button", { name: "Show more" }).click();
      }
      await settle();
      assert.strictEqual(await t.page.locator(".lens-games .lens-more").isVisible(), false);
      assert.deepStrictEqual(t.sent("POST /api/lens/games").map((e) => e.body.offset), offsets);
      const links = await rows.evaluateAll((a) => a.map((x) => x.getAttribute("href").slice(7)));
      assert.deepStrictEqual(links, n ? p.games.map((g) => g.row.id) : []);
      if (!n) assert.strictEqual(await t.page.locator(".lens-games p").textContent(), "No games match.");
    });
  }

  check("another order or another filter starts the games from the top", async () => {
    const t = await open(new Pocket().many(121));
    await t.button("Show").click();
    const rows = t.page.locator(".lens-games .spine");
    await rows.first().waitFor();
    assert.ok(await t.page.locator(".lens-games h3").evaluate((x) => x.getBoundingClientRect().top < 60), "the games start at the top of the window");
    await t.page.locator(".lens-games").getByRole("button", { name: "Show more" }).click();
    await until(async () => (await rows.count()) === 120, () => "120 rows");
    await t.page.getByLabel("Order").selectOption("rating");
    await until(async () => (await rows.count()) === 60 && (await rows.first().textContent()).includes("Example 121"), () => "the new order");
    assert.deepStrictEqual(t.sent("POST /api/lens/games").map((e) => [e.body.order, e.body.offset]), [["name", 0], ["name", 60], ["rating", 0]]);
    await t.button(/^System/).click();
    await t.button("Include GBA").click();
    await until(() => t.sent("POST /api/lens/games").length === 4, () => "the games of the new filter");
    await until(async () => (await rows.count()) === 60, () => "60 rows");
    const b = last(t.sent("POST /api/lens/games")).body;
    assert.deepStrictEqual([b.offset, b.set.length], [0, 1]);
  });

  check("a page without games before the end is said, not asked for in a loop", async () => {
    const t = await open(new Pocket().many(61));
    await t.button("Show").click();
    await until(async () => (await t.page.locator(".lens-games .spine").count()) === 60, () => "the first page");
    t.on("POST /api/lens/games", { after: (a) => ({ ...a, json: { ...a.json, games: [] } }) });
    const more = t.page.locator(".lens-games").getByRole("button", { name: "Show more" });
    await more.click();
    await t.page.getByText("The Pocket sent fewer games than it counted. Try again.").waitFor();
    await settle();
    assert.strictEqual(t.sent("POST /api/lens/games").length, 2);
    await more.click();
    await until(async () => (await t.page.locator(".lens-games .spine").count()) === 61, () => "the last game");
  });

  // --- saving ---

  check("save a new shelf: one press, one save, as in example 8", async () => {
    const p = new Pocket();
    const t = await open(p);
    await racing(t);
    const slow = gate();
    t.on("POST /api/lens/shelf", { after: async (a) => { await slow.p; return a; } });
    await t.save.evaluate((b) => { b.click(); b.click(); });
    await until(() => t.saves().length === 1, () => "the save");
    await t.save.evaluate((b) => b.click());
    assert.strictEqual(await t.save.textContent(), "Saving…");
    slow.open();
    await until(() => t.page.url().endsWith("#/shelves"), () => "the list of shelves");
    await t.page.locator(".toast", { hasText: "Saved “GBA · not Sports”" }).waitFor();
    await t.page.locator("#main .spine", { hasText: "GBA · not Sports" }).waitFor();
    assert.strictEqual(t.saves().length, 1);
    once(t.saves()[0]);
    assert.deepStrictEqual(without(t.saves()[0]), without(EXAMPLES[8]));
    assert.deepStrictEqual(t.sent("POST /api/lens/shelf")[0].answer, EXAMPLES[9]);
    assert.strictEqual(p.shelves.length, 2);
    // The next new shelf starts empty.
    await t.go("#/lens");
    await t.total(3);
    assert.strictEqual(await t.page.locator(".lens-chip").count(), 0);
  });

  check("change a shelf: the shown revision and only the differences, as in example 10", async () => {
    const p = new Pocket();
    const t = await open(p, "#/lens/k3f9a1.17.4");
    await t.button(/^Family/).click();
    await t.button("Exclude Sports").click();
    await t.page.getByLabel("Show on Home").uncheck();
    await t.save.click();
    await until(() => t.page.url().endsWith("#/shelves"), () => "the list of shelves");
    assert.deepStrictEqual(t.saves().map(without), [without(EXAMPLES[10])]);
    assert.deepStrictEqual(t.sent("POST /api/lens/shelf")[0].answer, EXAMPLES[11]);
    // What the page never showed as a filter of the library is still in the shelf.
    assert.deepStrictEqual(p.shelves[0].marks.map((m) => m.key), ["gba", "old", "sports"]);
    // Opened again: pin and order are the saved ones, a second change goes with a mark of its own.
    await t.go("#/lens/k3f9a1.17.5");
    await t.total(2);
    assert.strictEqual(await t.page.getByLabel("Show on Home").isChecked(), false);
    await t.save.click();
    await t.says("Nothing has changed yet.");
    await t.page.getByLabel("Order").selectOption("year");
    await t.save.click();
    await until(() => t.saves().length === 2, () => "the second save");
    assert.deepStrictEqual(without(t.saves()[1]), { gen: "k3f9a1-41", ref: "k3f9a1.17.5", set: [], order: "year" });
    assert.notStrictEqual(once(t.saves()[0]), once(t.saves()[1]));
    assert.strictEqual(p.shelves[0].pinned, false);
  });

  check("a press right after a tap saves what was tapped, under the name of these filters", async () => {
    const t = await open(new Pocket());
    await racing(t);
    const slow = gate();
    t.on("POST /api/lens/query", { after: async (a) => { await slow.p; return a; } });
    await t.button("Exclude Sports").click();
    await t.save.click();
    await settle();
    assert.strictEqual(t.saves().length, 0);
    slow.open();
    await until(() => t.saves().length === 1, () => "the save");
    assert.deepStrictEqual([t.saves()[0].name, t.saves()[0].set.length], ["GBA", 1]);
  });

  check("Lens switched off: asked first, then turned on with the shelf", async () => {
    const p = new Pocket({ lensOn: false });
    const t = await open(p);
    await racing(t);
    await t.page.getByText("Lens is off on the Pocket. Saving turns it on, so the shelf shows on Home.").waitFor();
    await t.save.click();
    await t.says("Tick “Turn Lens on”");
    await settle();
    assert.strictEqual(t.saves().length, 0);
    await t.page.getByLabel("Turn Lens on").check();
    await t.save.click();
    await until(() => p.written === 1, () => "the shelf");
    assert.strictEqual(t.saves()[0].turnOnLens, true);
    // Switched off while the builder was open.
    const q = new Pocket(), u = await open(q);
    await racing(u);
    q.lensOn = false;
    await u.save.click();
    await u.says("Tick “Turn Lens on”");
    await u.page.getByLabel("Turn Lens on").check();
    await u.save.click();
    await until(() => q.written === 1, () => "the shelf");
    assert.deepStrictEqual(u.saves().map((b) => b.turnOnLens), [false, true]);
    assert.notStrictEqual(u.saves()[0].once, u.saves()[1].once);
  });

  check("names: taken, missing, too long, never cut", async () => {
    const p = new Pocket(), t = await open(p);
    await racing(t);
    await t.name.fill("GBA");
    await t.save.click();
    await t.says("Another shelf has this name.");
    assert.strictEqual(await t.name.getAttribute("aria-invalid"), "true");
    assert.strictEqual(await t.name.evaluate((x) => x === document.activeElement), true);
    await t.name.fill("  ");
    await t.save.click();
    await t.says("Give the shelf a name.");
    await t.name.fill("🎮".repeat(41));
    await t.save.click();
    await t.says("40 characters at most");
    assert.strictEqual(await t.name.inputValue(), "🎮".repeat(41));
    // A suggestion that is too long is shown whole and is the player's to shorten.
    const q = new Pocket(), u = await open(q), long = "GBA or Super Nintendo · not Sports · not Puzzle";
    u.on("POST /api/lens/query", { always: true, after: (a) => ({ ...a, json: { ...a.json, suggestedName: long } }) });
    await u.button(/^System/).click();
    await u.button("Include GBA").click();
    await until(async () => (await u.name.inputValue()) === long, () => "the whole suggestion");
    await u.save.click();
    await u.says("40 characters at most");
    assert.strictEqual(u.saves().length, 0);
    await t.name.fill("a\u200bb");
    await t.save.click();
    await t.says("a character the Pocket cannot use");
    assert.strictEqual(t.saves().length, 1);
    await t.name.fill("  My   " + "🎮".repeat(37));
    await t.save.click();
    await until(() => p.written === 1, () => "the shelf");
    assert.strictEqual(last(t.saves()).name, "My " + "🎮".repeat(37));
  });

  check("fifty shelves: no new one, but changes still save", async () => {
    const p = new Pocket();
    while (p.shelves.length < 50) p.shelves.push({ id: 100 + p.shelves.length, rev: 1, name: "Shelf " + p.shelves.length, order: "name", pinned: false, marks: [] });
    const t = await open(p);
    await t.says("The Pocket has 50 smart shelves");
    await t.free(false);
    await t.save.evaluate((b) => b.click());
    await settle();
    assert.strictEqual(t.saves().length, 0);
    await t.go("#/lens/k3f9a1.17.4");
    await t.free(true);
    await t.page.getByLabel("Show on Home").uncheck();
    await t.save.click();
    await until(() => p.written === 1, () => "the change");
  });

  check("no room for the draft in the browser: nothing is sent", async () => {
    const p = new Pocket(), t = await open(p);
    await racing(t);
    await t.page.evaluate(() => { Storage.prototype.setItem = () => { throw new DOMException("full", "QuotaExceededError"); }; });
    await t.save.click();
    await t.says("nothing was sent");
    assert.strictEqual(t.saves().length, 0);
    await t.free(true);
  });

  // --- conflicts ---

  check("the library changed: the draft stays, a new count, and only a new press saves", async () => {
    const p = new Pocket(), t = await open(p);
    await racing(t);
    await t.name.fill("Races");
    p.gen++;
    p.games.push({ row: p.row(3), tags: { system: ["gba"], family: ["racing"] } });
    await t.save.click();
    await t.says("Your library changed. Check the result and save again.");
    await t.total(3);
    assert.strictEqual(await t.name.inputValue(), "Races");
    assert.deepStrictEqual(await t.page.locator(".lens-chip-name").allTextContents(), ["GBA", "not Sports"]);
    await settle();
    assert.strictEqual(t.saves().length, 1);
    await t.save.click();
    await until(() => p.written === 1, () => "the shelf");
    assert.deepStrictEqual(t.saves().map((b) => b.gen), ["k3f9a1-41", "k3f9a1-42"]);
    assert.notStrictEqual(t.saves()[0].once, t.saves()[1].once);
  });

  check("the Pocket starts anew under a new shelf: the draft stays and saves with a new press", async () => {
    const p = new Pocket(), t = await open(p);
    await racing(t);
    p.run = "z8";
    await t.save.click();
    await t.says("Your library changed. Check the result and save again.");
    await t.total(2);
    assert.strictEqual(p.written, 0);
    await t.save.click();
    await until(() => p.written === 1, () => "the shelf");
    assert.deepStrictEqual(t.saves().map((b) => b.gen), ["k3f9a1-41", "z8-41"]);
  });

  check("two tabs: the second never writes over the first", async () => {
    const p = new Pocket();
    const a = await open(p, "#/lens/k3f9a1.17.4");
    const b = await open(p, "#/lens/k3f9a1.17.4");
    await b.button(/^Family/).click();
    await b.button("Exclude Sports").click();
    await b.total(2);
    await a.page.getByLabel("Order").selectOption("year");
    await a.save.click();
    await until(() => p.written === 1, () => "the first tab's save");
    await b.poll();
    await b.says("This shelf changed on the Pocket.");
    await b.free(false);
    await b.poll();
    await settle();
    assert.strictEqual(b.saves().length, 0);
    assert.deepStrictEqual([p.shelves[0].order, p.shelves[0].rev, p.shelves[0].marks.length], ["year", 5, 2]);
    assert.ok(!b.log.some((e) => (e.query || "").includes("17.5") || (e.body && e.body.ref === "k3f9a1.17.5")), "never the other revision");
    // The draft becomes a new shelf only by the player's own steps.
    await b.button("Use as a new shelf").click();
    await b.says("This is a new shelf now. Check its filters, then save it.");
    await b.total(2);
    assert.deepStrictEqual(await b.page.locator(".lens-chip-name").allTextContents(), ["GBA", "not old", "not Sports"]);
    await b.save.click();
    await until(() => p.written === 2, () => "the new shelf");
    assert.deepStrictEqual(without(last(b.saves())), { gen: "k3f9a1-41", new: true, set: [EXAMPLES[8].set[0], { facet: "family", key: "old", mark: "exclude" }, EXAMPLES[8].set[1]], name: "GBA · not Sports", order: "name", pinned: true, turnOnLens: false });
    assert.strictEqual(p.shelves[0].order, "year");
  });

  check("changed or deleted between the last count and the save", async () => {
    for (const [how, said] of [["changed", "This shelf changed on the Pocket."], ["gone", "This shelf is no longer there."]]) {
      const p = new Pocket(), t = await open(p, "#/lens/k3f9a1.17.4");
      await t.button(/^Family/).click();
      await t.button("Exclude Sports").click();
      await t.total(2);
      if (how === "gone") p.shelves = []; else p.shelves[0].rev++;
      await t.save.click();
      await t.says(said);
      await settle();
      assert.strictEqual(t.saves().length, 1);
      assert.strictEqual(p.written, 0);
      await t.says(how === "gone" ? "There are no smart shelves on the Pocket now." : "On the Pocket now: GBA");
      // Still the same after a reload, with the draft.
      await t.page.reload();
      await t.says(said);
      assert.deepStrictEqual(await t.page.locator(".lens-chip-name").allTextContents(), ["GBA", "not old", "not Sports"]);
      await t.button("Discard my changes").click();
      await until(() => t.page.url().endsWith("#/shelves"), () => "the list of shelves");
      assert.strictEqual(await t.page.evaluate(() => sessionStorage.length), 0);
    }
  });

  check("a filter group the Pocket no longer offers is named, not dropped in silence", async () => {
    const p = new Pocket();
    p.shelves[0].marks.push({ facet: "stickers", key: "4", mark: "include" });
    const t = await open(p, "#/lens/k3f9a1.17.4");
    await t.page.getByLabel("Show on Home").uncheck();
    p.shelves[0].rev++;
    await t.save.click();
    await t.button("Use as a new shelf").click();
    await t.says("Left out: 4.");
    assert.deepStrictEqual(await t.page.locator(".lens-chip-name").allTextContents(), ["GBA", "not old"]);
  });

  check("a shelf changed on the Pocket shows with the next status", async () => {
    const p = new Pocket(), t = await open(p, "#/lens/k3f9a1.17.4");
    p.shelves[0].rev++;
    p.rev++;
    await t.poll();
    await t.says("This shelf changed on the Pocket.");
    await t.button("Back to shelves").click();
    await until(() => t.page.url().endsWith("#/shelves"), () => "the list of shelves");
  });

  // --- lost answers ---

  const LOST = {
    "the connection breaks": (a) => ({ ...a, lost: true }),
    "the answer is not JSON": (a) => ({ ...a, raw: '{"ok":tr' }),
    "the answer says nothing": (a) => ({ ...a, raw: "{}" }),
    "429": () => ({ status: 429, json: { error: "Busy.", code: "busy" }, headers: { "Retry-After": "2" } }),
    "503 without a code": () => ({ status: 503, json: { error: "Busy." } }),
    "500 without a code": () => ({ status: 500, json: { error: "Something went wrong." } }),
  };
  for (const [how, after] of Object.entries(LOST)) {
    check("saved, but " + how + ": only Check again, with the same pair", async () => {
      const p = new Pocket(), t = await open(p);
      await racing(t);
      t.on("POST /api/lens/shelf", { after });
      await t.page.evaluate(() => scrollTo(0, 0));
      await t.save.click();
      await t.says("Not sure “GBA · not Sports” was saved.");
      await until(async () => (await t.focus()) === "Check again", () => "the focus on Check again");
      assert.strictEqual(await t.page.evaluate(() => scrollY), 0, "the player's place on the page stays");
      await t.free(false);
      await t.save.evaluate((b) => b.click());
      await t.poll();
      // The first question is lost too, the second is turned away: still locked.
      t.on("POST /api/lens/saved", { after: (a) => ({ ...a, lost: true }) });
      t.on("POST /api/lens/saved", { instead: () => ({ status: 429, json: { error: "Busy.", code: "busy" }, headers: { "Retry-After": "2" } }) });
      for (let i = 1; i <= 2; i++) {
        await t.button("Check again").click();
        await until(() => t.checks().length === i, () => "question " + i);
        await t.button("Check again").waitFor();
        await t.free(false);
      }
      p.gen++;
      await t.button("Check again").click();
      await until(() => t.page.url().endsWith("#/shelves"), () => "the list of shelves");
      assert.strictEqual(t.saves().length, 1);
      const pair = { gen: "k3f9a1-41", once: t.saves()[0].once };
      assert.deepStrictEqual(t.checks(), [pair, pair, pair]);
      assert.deepStrictEqual([p.written, p.shelves.length], [1, 2]);
    });
  }

  // How each of the five outcomes comes about, what the page says, and what a new press does then.
  const OUTCOMES = {
    saved: { after: (a) => ({ ...a, lost: true }) },
    refused: { before: (p) => { p.shelves.push({ id: 40, rev: 1, name: "GBA · not Sports", order: "name", pinned: false, marks: [] }); }, after: (a) => ({ ...a, lost: true }), says: "Another shelf has this name." },
    not_saved: { instead: () => ({ status: 503, json: { error: "Busy." } }), says: "It was not saved." },
    spent: { instead: (p) => (b) => { p.answered.set(b.once, null); return { lost: true }; }, says: "Check your shelves, then save again if it's missing.", lists: true },
    restarted: { after: (a) => ({ ...a, lost: true }), then: (p) => { p.run = "z8"; p.answered.clear(); }, says: "Check your shelves, then save again if it's missing.", lists: true },
  };
  for (const [state, o] of Object.entries(OUTCOMES)) {
    check("Check again: " + state, async () => {
      const p = new Pocket(), t = await open(p);
      await racing(t);
      if (o.before) o.before(p);
      const shelves = p.shelves.length;
      t.on("POST /api/lens/shelf", { after: o.after, instead: o.instead && (state === "spent" ? o.instead(p) : o.instead) });
      await t.save.click();
      await t.says("Not sure");
      if (o.then) o.then(p);
      await t.button("Check again").click();
      if (state === "saved") {
        await until(() => t.page.url().endsWith("#/shelves"), () => "the list of shelves");
        assert.strictEqual(p.shelves.length, shelves + 1);
        return;
      }
      await t.says(o.says);
      assert.strictEqual(last(t.sent("POST /api/lens/saved")).answer.state, state);
      if (o.lists) await t.says("On the Pocket now: GBA");
      await t.total(2);
      await t.free(true);
      await settle();
      assert.strictEqual(t.saves().length, 1);
      assert.deepStrictEqual(await t.page.locator(".lens-chip-name").allTextContents(), ["GBA", "not Sports"]);
      if (state !== "restarted") {
        await t.name.fill("Races");
        await t.save.click();
        await until(() => p.shelves.length === shelves + 1, () => "the shelf after a new press");
        assert.notStrictEqual(t.saves()[1].once, t.saves()[0].once);
      }
    });
  }

  check("a save that comes late, after Check again, writes nothing", async () => {
    const p = new Pocket(), t = await open(p);
    await racing(t);
    let late;
    t.on("POST /api/lens/shelf", { instead: (b) => { late = b; return { lost: true }; } });
    await t.save.click();
    await t.says("Not sure");
    await t.button("Check again").click();
    await t.says("It was not saved.");
    assert.strictEqual(p.answer("POST", "/api/lens/shelf", null, late).json.code, "spent");
    assert.strictEqual(p.written, 0);
  });

  check("reload with an open question: Check again before anything else, with the old pair", async () => {
    const p = new Pocket(), t = await open(p, "#/lens/k3f9a1.17.4");
    await t.button(/^Family/).click();
    await t.button("Exclude Sports").click();
    await t.total(2);
    t.on("POST /api/lens/shelf", { after: (a) => ({ ...a, lost: true }) });
    await t.save.click();
    await t.says("Not sure “GBA” was saved.");
    p.gen += 3;
    const before = t.log.length;
    await t.page.reload();
    await t.says("Not sure “GBA” was saved.");
    assert.deepStrictEqual(await t.page.locator(".lens-chip-name").allTextContents(), ["GBA", "not old", "not Sports"]);
    assert.strictEqual(await t.page.locator(".lens-title").textContent(), "GBA");
    await t.poll();
    await t.free(false);
    assert.ok(!t.log.slice(before).some((e) => e.at.includes("/api/lens")), "nothing of the builder is asked before the question is");
    await t.button("Check again").click();
    await until(() => t.page.url().endsWith("#/shelves"), () => "the list of shelves");
    assert.deepStrictEqual(t.checks(), [{ gen: "k3f9a1-41", once: t.saves()[0].once }]);
    assert.strictEqual(t.saves().length, 1);
    assert.strictEqual(p.shelves[0].rev, 5);
  });

  check("reload with an open question: refused because Lens is off, the filters stay and the next save turns it on", async () => {
    const p = new Pocket(), t = await open(p);
    await racing(t);
    p.lensOn = false;
    t.on("POST /api/lens/shelf", { after: (a) => ({ ...a, lost: true }) });
    await t.save.click();
    await t.says("Not sure");
    await t.page.reload();
    await t.says("Not sure");
    await t.button("Check again").click();
    await t.says("Tick “Turn Lens on”");
    await t.free(true);
    assert.deepStrictEqual(await t.page.locator(".lens-chip-name").allTextContents(), ["GBA", "not Sports"]);
    await t.page.getByLabel("Turn Lens on").check();
    await t.save.click();
    await until(() => p.written === 1, () => "the shelf");
    assert.deepStrictEqual(t.saves().map((b) => b.turnOnLens), [false, true]);
    assert.notStrictEqual(t.saves()[0].once, t.saves()[1].once);
  });

  check("leaving during a save does not free it, coming back finds its answer", async () => {
    const p = new Pocket(), t = await open(p);
    await racing(t);
    const slow = gate();
    t.on("POST /api/lens/shelf", { after: async (a) => { await slow.p; return a; } });
    await t.save.click();
    await until(() => t.saves().length === 1, () => "the save");
    await t.go("#/shelves");
    await t.page.getByRole("heading", { name: "Smart shelves" }).waitFor();
    await t.go("#/lens");
    await until(async () => (await t.save.textContent()) === "Saving…", () => "still saving");
    await t.save.evaluate((b) => b.click());
    await settle();
    assert.strictEqual(t.saves().length, 1);
    // Another shelf's builder says that this one is open.
    await t.go("#/lens/k3f9a1.17.4");
    await t.page.getByText("An earlier save is still open: “GBA · not Sports”.").waitFor();
    await t.go("#/shelves");
    await t.page.getByRole("heading", { name: "Smart shelves" }).waitFor();
    slow.open();
    await t.page.locator(".toast", { hasText: "Saved “GBA · not Sports”" }).waitFor();
    await t.page.locator("#main .spine", { hasText: "GBA · not Sports" }).waitFor();
    assert.deepStrictEqual([t.saves().length, p.written], [1, 1]);
    assert.strictEqual(await t.page.evaluate(() => sessionStorage.length), 0);
  });

  check("the card fails: the draft stays and a new press has a new mark", async () => {
    const p = new Pocket({ cardFails: true }), t = await open(p);
    await racing(t);
    await t.save.click();
    await t.says("The Pocket couldn't save it.");
    await t.says("On the Pocket now: GBA");
    p.cardFails = false;
    await t.total(2);
    await t.free(true);
    await t.save.click();
    await until(() => p.written === 1, () => "the shelf");
    assert.notStrictEqual(t.saves()[0].once, t.saves()[1].once);
  });

  check("signing out drops every draft, and nothing secret is in one", async () => {
    const t = await open(new Pocket());
    await racing(t);
    const kept = await t.page.evaluate(() => JSON.stringify({ ...sessionStorage }));
    assert.ok(kept.includes("sports") && !kept.includes("token"), kept);
    await t.page.evaluate(() => PocketLens.forget());
    assert.strictEqual(await t.page.evaluate(() => sessionStorage.length), 0);
    // Another browser name on the same address: not this player's draft.
    await t.page.evaluate((d) => sessionStorage.setItem("pocket-lens:new", d), JSON.stringify({ v: 1, who: "paired|Else", delta: [{ facet: "family", key: "sports", mark: "exclude" }], labels: [] }));
    await t.page.reload();
    await t.total(3);
    assert.strictEqual(await t.page.locator(".lens-chip").count(), 0);
  });

  // --- a Pocket that is not ready ---

  check("reading the library: asked again after two seconds; games waiting for Home are named", async () => {
    const p = new Pocket({ state: "indexing" }), t = await open(p, "#/lens", { wait: false });
    await t.says("Curator is reading your library. This takes a moment.");
    await t.free(false);
    const at = Date.now();
    p.state = "ready";
    await t.total(3);
    assert.ok(Date.now() - at > 1000, "not at once");
    await racing(t);
    Object.assign(p, { state: "indexing", waiting: true });
    p.gen++;
    await t.poll();
    await t.says("New games are waiting. Go to Home on the Pocket to add them.");
    await t.free(false);
    const asked = t.log.filter((e) => e.at.includes("/api/lens")).length;
    await settle(2300);
    assert.strictEqual(t.log.filter((e) => e.at.includes("/api/lens")).length, asked, "waits for the status");
    Object.assign(p, { state: "ready", waiting: false });
    await t.poll();
    await t.total(2);
    await t.free(true);
  });

  check("a game or a restore: the filters stay and work goes on afterwards", async () => {
    for (const [state, said] of [["playing", "A game is running."], ["restoring", "The Pocket is restoring a backup."]]) {
      const p = new Pocket(), t = await open(p);
      await racing(t);
      p.state = state;
      await t.button("Exclude Racing").click();
      await t.says(said);
      await t.free(false);
      assert.strictEqual(await t.count.textContent(), "", "no number that is not counted");
      p.state = "ready";
      p.gen++;
      await t.poll();
      await t.total(0);
      await t.page.getByText("No games match. Remove a filter to see games again.").waitFor();
      assert.deepStrictEqual(await t.page.locator(".lens-chip-name").allTextContents(), ["GBA", "not Sports", "not Racing"]);
      await t.free(true);
    }
  });

  check("no connection, as when Android puts the app away: goes on when it is back", async () => {
    const p = new Pocket(), t = await open(p);
    await racing(t);
    t.on("POST /api/lens/query", { after: () => ({ lost: true }) });
    await t.button("Exclude Sports").click();
    await t.says("The Pocket did not answer.");
    await t.free(false);
    await t.poll();
    await t.total(3);
    t.on("POST /api/lens/query", { after: () => ({ lost: true }) });
    await t.button("Exclude Sports").click();
    await t.button("Try again").click();
    await t.total(2);
    await t.free(true);
  });

  check("a busy Pocket is asked again after the time it names", async () => {
    const t = await open(new Pocket());
    await t.button(/^Family/).click();
    await t.button("Include Sports").waitFor();
    await t.total(3);
    t.on("POST /api/lens/query", { instead: () => ({ status: 429, json: { error: "Busy.", code: "busy" }, headers: { "Retry-After": "1" } }) });
    const at = Date.now();
    await t.button("Include Sports").click();
    await t.total(1);
    assert.ok(Date.now() - at > 900, "not at once");
  });

  check("an empty library says so and leads to Upload", async () => {
    const t = await open(new Pocket().many(3), "#/lens", { wait: false });
    await t.total(3);
    t.pocket.games = [];
    t.pocket.gen++;
    await t.poll();
    await t.page.locator(".lens-empty", { hasText: "No games on the Pocket yet." }).waitFor();
    assert.strictEqual(await t.page.locator(".lens-empty a").getAttribute("href"), "#/upload");
    assert.strictEqual(await t.page.locator(".lens-facets").isVisible(), false);
  });

  // --- reach, sound and size ---

  check("only the number of games is read out, and the page's own voice comes back", async () => {
    const t = await open(new Pocket());
    const voices = () => t.page.evaluate(() => [...document.querySelectorAll('[aria-live]:not([aria-live="off"]), [role="status"], [role="alert"], output')].filter((x) => x.checkVisibility()).map((x) => x.className || x.id));
    await t.button(/^Family/).click();
    await t.button("Exclude Sports").click();
    await t.total(2);
    assert.deepStrictEqual(await voices(), ["lens-count"]);
    assert.strictEqual(await t.page.locator("#main").getAttribute("aria-live"), "off");
    await t.go("#/shelves");
    await t.page.getByRole("heading", { name: "Smart shelves" }).waitFor();
    assert.strictEqual(await t.page.locator("#main").getAttribute("aria-live"), "polite");
    assert.strictEqual(await t.page.evaluate(() => document.documentElement.className), "");
  });

  check("by keyboard alone: open, include, exclude, save, with the focus always seen", async () => {
    const p = new Pocket(), t = await open(p, "#/lens", { width: 1440, height: 900 });
    const to = async (name) => {
      for (let i = 0; i < 60; i++) {
        await t.page.keyboard.press("Tab");
        if (await t.page.evaluate((n) => { const a = document.activeElement; return (a.getAttribute("aria-label") || a.textContent) === n && Boolean(a.closest(".lens")); }, name)) {
          const seen = await t.page.evaluate(() => {
            const a = document.activeElement, r = a.getBoundingClientRect(), o = getComputedStyle(a);
            const top = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
            return o.outlineStyle !== "none" && parseFloat(o.outlineWidth) >= 2 && (a === top || a.contains(top));
          });
          assert.ok(seen, name + " has the focus and shows it, uncovered");
          return;
        }
      }
      assert.fail("Tab never reaches " + name);
    };
    await to("Include GBA");
    await t.page.keyboard.press("Space");
    await t.lit("Include GBA", true);
    assert.strictEqual(await t.focus(), "Include GBA");
    await t.button(/^Family/).focus();
    await t.page.keyboard.press("Enter");
    await t.button("Exclude Sports").waitFor();
    await to("Exclude Sports");
    await t.page.keyboard.press("Enter");
    await t.total(2);
    await to("Save shelf");
    await t.page.keyboard.press("Enter");
    await until(() => p.written === 1, () => "the shelf");
  });

  /// A library as a player has it: many groups, long names, a long list of filters.
  function big(over) {
    const p = new Pocket(over);
    const add = (facet, label, values) => p.facets.push({ id: facet, label, values: values.map((v) => ({ key: v.toLowerCase().replace(/\W+/g, "-"), label: v })) });
    p.facets[0].values.push({ key: "snes", label: "Super Nintendo" }, { key: "psx", label: "PlayStation" }, { key: "nds", label: "Nintendo DS" });
    p.facets[1].values.push(...["Role-playing", "Puzzle", "Platformer", "Fighting", "Strategy", "Shoot 'em up", "Adventure", "Simulation"].map((v) => ({ key: v.toLowerCase(), label: v })));
    add("mechanics", "Mechanics", ["Turn-based battles", "Deck building", "Rhythm", "Physics", "Donaudampfschifffahrtsgesellschaftskapitän"]);
    add("players", "Players", ["Solo", "Co-op", "Versus"]);
    add("length", "Length", ["Under 5 hours", "5 to 15 hours", "15 to 40 hours", "40+ hours"]);
    add("mood", "Mood", Array.from({ length: 130 }, (_, i) => "Mood number " + (i + 1)));
    const pick = (f, i) => { const v = p.facets.find((x) => x.id === f).values; return v[i % v.length].key; };
    const NAMES = ["Golden Sun", "Metroid Fusion", "The Legend of Zelda: A Link to the Past & Four Swords", "Tetris", "Advance Wars", "Castlevania: Aria of Sorrow", "WarioWare, Inc.: Mega Microgame$!"];
    p.games = Array.from({ length: 137 }, (_, i) => ({ row: { ...p.row(i), name: NAMES[i % NAMES.length], secs: i * 700, status: ["not_started", "playing", "completed"][i % 3], stripe: ["#334455", "#8b2f3a", "#3a7d5c"][i % 3] },
      tags: Object.fromEntries(p.facets.map((f, n) => [f.id, [pick(f.id, i * (n + 1) + (i >> 2))]])) }));
    p.shelves[0].marks = [{ facet: "system", key: "gba", mark: "include" }, { facet: "system", key: "snes", mark: "include" }, { facet: "family", key: "puzzle", mark: "exclude" }, { facet: "family", key: "old", mark: "exclude" }];
    p.shelves[0].name = "Portable classics";
    return p;
  }

  /// Nothing wider than the window, every control big enough, no text cut off, the last row clear of the bar.
  async function measure(t, what) {
    const bad = await t.page.evaluate(async () => {
      const out = [], root = document.scrollingElement;
      if (root.scrollWidth > innerWidth) out.push("scrolls sideways: " + root.scrollWidth + " > " + innerWidth);
      const name = (x) => (x.getAttribute("aria-label") || x.textContent || x.id || x.className).slice(0, 40);
      for (const x of document.querySelectorAll(".lens button, .lens select, .lens input, .lens a")) {
        if (!x.checkVisibility() || x.closest(".spine")) continue;
        const r = (x.type === "checkbox" ? x.closest("label") : x).getBoundingClientRect();
        if (r.width < 43.9 || r.height < 43.9) out.push("small: " + name(x) + " " + r.width.toFixed(1) + "x" + r.height.toFixed(1));
      }
      for (const x of document.querySelectorAll(".lens *")) {
        if (!x.checkVisibility() || !x.childElementCount && !x.textContent) continue;
        const r = x.getBoundingClientRect();
        if (r.left < -0.5 || r.right > innerWidth + 0.5) out.push("outside: " + name(x));
        const o = getComputedStyle(x);
        if (x.scrollWidth > x.clientWidth + 1 && x.clientWidth && o.display !== "inline" && !x.matches("select, input, .spine")) out.push("too wide inside: " + (x.className || x.tagName) + " " + name(x));
      }
      const barAt = document.querySelector(".lens-bar");
      const rows = [...document.querySelectorAll(".lens-row, .lens-card > *, .lens-games .spine")].filter((x) => x.checkVisibility());
      for (const x of [rows[rows.length - 1], [...document.querySelectorAll(".lens-row")].pop()]) {
        if (!x) continue;
        x.scrollIntoView({ block: "end" });
        const box = x.getBoundingClientRect();
        if (barAt.checkVisibility() && box.bottom > barAt.getBoundingClientRect().top + 0.5) out.push("under the bar: " + name(x));
      }
      scrollTo(0, 0);
      return out;
    });
    assert.deepStrictEqual(bad, [], what);
    looks.add(what);
  }

  // Every width with a change of layout around it, the screens the companion is opened on, and short windows.
  const SIZES = [[320, 568], [360, 740], [390, 844], [768, 1024], [999, 800], [1000, 800], [1440, 900], [740, 360], [640, 480], [720, 720], [750, 560], [960, 720], [1024, 768], [1280, 720], [1920, 1080], [2560, 1600]];
  for (const scheme of ["dark", "light"]) {
    check("every size, " + scheme + ": all in reach and nothing cut off", async () => {
      const t = await open(big(), "#/lens/k3f9a1.17.4", { scheme });
      for (const [width, height] of SIZES) {
        await t.page.setViewportSize({ width, height });
        for (const group of ["Family", "Mechanics", "Mood"]) {
          const tab = t.page.locator(".lens-facet", { hasText: group });
          if ((await tab.getAttribute("aria-expanded")) !== "true") await tab.click();
          await t.page.locator(".lens-row").first().waitFor();
          await measure(t, `${width}x${height} ${scheme} en ${group}`);
        }
      }
      await t.button("Show").click();
      await t.page.locator(".lens-games .spine").first().waitFor();
      for (const [width, height] of SIZES) {
        await t.page.setViewportSize({ width, height });
        await measure(t, `${width}x${height} ${scheme} en games`);
      }
    });
  }

  for (const lang of LENS_LANGS) {
    check("in " + lang + ": the buttons fit, with every message above them", async () => {
      for (const [width, height] of [[360, 740], [1000, 800]]) {
        const p = big({ lang, lensOn: false }), t = await open(p, "#/lens/k3f9a1.17.4", { width, height });
        await t.page.locator(".lens-facet").nth(1).click();
        await t.page.locator(".lens-row").first().waitFor();
        await measure(t, `${width}x${height} dark ${lang}`);
        await t.save.click(); // nothing changed, or Lens is off
        await t.message.waitFor();
        await measure(t, `${width}x${height} dark ${lang} with a message`);
        p.shelves[0].rev++;
        p.rev++;
        await t.page.locator(".lens-check input").first().click();
        await t.poll();
        await t.page.locator(".lens-message-actions button").nth(1).waitFor();
        await measure(t, `${width}x${height} dark ${lang} with a conflict`);
      }
    });
  }

  for (const [kind, width, height, scale] of [["mobile-360", 360, 740, 2], ["desktop-1440", 1440, 900, 1280 / 1440]]) {
    for (const scheme of ["dark", "light"]) {
      check(`pictures of the states, ${kind} ${scheme}`, async () => {
        const at = (name) => t.shoot([kind, scheme, name].join("-"));
        let p = big(), t = await open(p, "#/lens", { width, height, scale, scheme });
        await settle(250);
        await at("1-new");
        await t.button(/^System/).click();
        if (width > 999) await t.button("Include GBA").waitFor();
        await t.button("Include GBA").click();
        await t.button(/^Family/).click();
        await t.button("Exclude Sports").click();
        await t.button("Exclude Puzzle").click();
        await until(async () => !(await t.page.locator(".lens-count.stale").count()), () => "the count");
        await t.page.mouse.move(0, 0);
        await at("2-filters");
        await t.name.scrollIntoViewIfNeeded();
        await at("3-shelf");
        await t.button("Show").click();
        await t.page.locator(".lens-games .spine").first().waitFor();
        await settle(100);
        await at("4-games");
        t.on("POST /api/lens/shelf", { after: (a) => ({ ...a, lost: true }) });
        await t.save.click();
        await t.says("Not sure");
        await at("5-not-sure");
        p = big({ lang: "de" });
        t = await open(p, "#/lens/k3f9a1.17.4", { width, height, scale, scheme });
        await t.page.locator(".lens-facet").nth(1).click();
        await t.page.locator(".lens-row").nth(1).locator(".exclude").click();
        await settle(200);
        p.shelves[0].rev++;
        p.rev++;
        await t.poll();
        await t.page.locator(".lens-message-actions button").nth(1).waitFor();
        await at("6-changed-de");
        t = await open(new Pocket({ games: [] }), "#/lens", { width, height, scale, scheme });
        await at("7-empty-library");
        p = big({ state: "indexing", waiting: true });
        t = await open(p, "#/lens", { width, height, scale, scheme, wait: false });
        await t.says("New games are waiting.");
        await at("8-waiting");
        p = big({ lensOn: false });
        t = await open(p, "#/lens", { width, height, scale, scheme });
        await t.button(/^Family/).click();
        await t.button("Include Puzzle").click();
        await t.button("Exclude Puzzle").click();
        await t.save.click();
        await t.says("Tick");
        await at("9-lens-off");
      });
    }
  }

  const version = browser.version();
  await Promise.all(Array.from({ length: 4 }, async () => { while (cases.length) await runCase(...cases.shift()); }));
  await browser.close();
  console.log(`lens builder, --lens=${mode}, Chromium ${version}: ${done.length} of ${done.length + failed.length} cases ok`);
  console.log("requests: " + [...routes].sort().map(([k, n]) => k + " " + n).join(", "));
  console.log(`looks measured: ${looks.size}; pictures: ${pictures.length} in ${proof}`);
  if (!done.length && !failed.length) throw new Error("no case ran");
  if (failed.length) process.exit(1);
}


async function main() {
  if (!OPTIONS.length) return polish();
  const lens = OPTIONS.map((o) => /^--lens=(mock|page)$/.exec(o)).find(Boolean);
  const only = OPTIONS.map((o) => /^--only=(.+)$/.exec(o)).find(Boolean);
  if (!lens || OPTIONS.length > (only ? 2 : 1)) throw new Error("unknown option: " + OPTIONS.join(" "));
  return lensInBrowser(lens[1], only ? only[1] : "");
}

main().catch((e) => { console.error(e); process.exit(1); });
