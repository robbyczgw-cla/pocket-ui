// Drives the real src/web/page/app.js and customize.js in Node: the "Themes & bezels" page shows each theme's own three
// colours. Attributes the page's CSP drops (style, on…) fail as they set nothing in a browser.
// Usage: node tests/web_customize_page.js <app.js> <customize.js>
"use strict";
const assert = require("assert");
const fs = require("fs");
const vm = require("vm");

class Node {}
class Text extends Node {
  constructor(s) { super(); this.text = String(s); }
}
class El extends Node {
  constructor(tag) {
    super();
    Object.assign(this, { tag, attrs: {}, kids: [], className: "", hidden: false, dataset: {}, value: "", on: {}, props: {} });
    this.style = { setProperty: (n, v) => { this.props[n] = String(v); } };
    this.classList = { toggle() {}, add() {}, remove() {} };
  }
  setAttribute(k, v) {
    if (/^(style|on.*)$/i.test(k)) throw new Error("the page's CSP drops this attribute: " + k);
    this.attrs[k] = String(v);
  }
  addEventListener(name, f) { assert.strictEqual(typeof f, "function", name); this.on[name] = f; }
  append(...k) { for (const x of k) this.kids.push(x instanceof Node ? x : new Text(x)); }
  replaceChildren(...k) { this.kids = []; this.append(...k); }
  remove() {}
  set textContent(s) { this.kids = [new Text(s)]; }
  get text() { return this.kids.map((k) => k.text).join(""); }
  all() { return [this, ...this.kids.filter((k) => k instanceof El).flatMap((k) => k.all())]; }
  byClass(c) { return this.all().filter((e) => e.className.split(" ").includes(c)); }
  querySelectorAll() { return []; }
  querySelector() { return null; }
}

function page(themes) {
  const els = {};
  const byId = (id) => (els[id] = els[id] || new El("div"));
  const reply = (json) => ({ ok: true, status: 200, headers: { get: () => "application/json" }, json: async () => json });
  const ctx = {
    console, URLSearchParams, Intl, Node, encodeURIComponent, decodeURIComponent,
    document: {
      documentElement: { lang: "en" }, visibilityState: "visible", body: new El("body"), getElementById: byId,
      createElement: (tag) => new El(tag), createElementNS: (_ns, tag) => new El(tag), createTextNode: (s) => new Text(s),
      querySelectorAll: () => [], querySelector: () => null, addEventListener() {},
    },
    location: { hash: "", pathname: "/", reload() {} }, history: { replaceState() {}, back() {} },
    setTimeout: () => 0, clearTimeout() {}, addEventListener() {}, scrollTo() {},
    fetch: async (path) => reply(path === "/api/themes" ? { themes } : path === "/api/frames" ? { systems: [], frames: [] } : {}),
  };
  ctx.window = ctx;
  vm.createContext(ctx);
  for (const f of process.argv.slice(2, 4)) vm.runInContext(fs.readFileSync(f, "utf8"), ctx, { filename: f });
  return { ctx, main: byId("main") };
}

(async () => {
  const theme = (slug, preview) => ({ slug, name: slug, active: false, hasWood: false, hasWallpaper: false, preview });
  const p = page([
    theme("cedar", { void: "#101820", label: "#f0e0c0", amber: "#d08030", chalk: "#ffffff" }),
    theme("harbour", { void: "#002233", label: "#ddeeff", amber: "#ffaa00", chalk: "#ffffff" }),
    theme("half", { void: "#111111", label: null, amber: "#333333" }),
    theme("bare", undefined),
  ]);
  await p.ctx.PocketCustomize.customizeView();
  const dots = p.main.byClass("cust-swatch").map((s) => s.byClass("cust-dot").map((d) => d.props["--dot"]));
  assert.deepStrictEqual(dots, [
    ["#101820", "#f0e0c0", "#d08030"],
    ["#002233", "#ddeeff", "#ffaa00"],
    // No colour: the variable stays unset, so the style sheet's hatching shows instead of a gap.
    ["#111111", undefined, "#333333"],
    [undefined, undefined, undefined],
  ]);
  for (const s of p.main.byClass("cust-swatch")) assert.strictEqual(s.attrs["aria-hidden"], "true", "the name beside it says it");
  for (const name of ["cedar", "harbour", "half", "bare"]) assert.ok(p.main.text.includes(name), name);

  // No theme at all: a line says so.
  const none = page([]);
  await none.ctx.PocketCustomize.customizeView();
  assert.ok(none.main.text.includes("No custom themes uploaded yet."), none.main.text);

  // Neither helper lets an attribute through that the CSP would drop in silence; what the page uses still works.
  const { h } = p.ctx.PocketWeb;
  const svg = vm.runInContext("svg", p.ctx);
  for (const make of [h, svg]) {
    for (const k of ["style", "Style", "onclick", "onload"]) assert.throws(() => make("a", { [k]: "x" }), /refused by the page's CSP/, k);
    assert.strictEqual(make("a", { href: "#/more" }).attrs.href, "#/more");
  }
  const click = () => {};
  assert.strictEqual(h("button", { onclick: click }).on.click, click);
  assert.strictEqual(h("input", { checked: true }).attrs.checked, "");
  console.log("web customize page: ok");
})().catch((e) => { console.error(e); process.exit(1); });
