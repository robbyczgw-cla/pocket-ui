// Game table view for the web companion (/table and #/table).
// Works while a game is running so a phone can serve as a live manual, guide reader and note pad.
"use strict";

(function () {
  async function tableView(gameId) {
    const q = gameId ? "?id=" + encodeURIComponent(gameId) : "";
    const data = await api("/api/table" + q);
    if (!data.game) {
      view(
        h("h1", {}, t("Game table")),
        h("p", { class: "quiet" }, t("Start a game on your Pocket to see its manual, guides and notes here."))
      );
      return;
    }

    const g = data.game;
    const idParam = "&id=" + encodeURIComponent(g.id);

    const head = h("div", { class: "label table-head", stripe: g.stripe },
      h("div", { class: "body" },
        h("div", { class: "sub" }, data.playing ? t("Now playing") : t("Last played")),
        h("h1", {}, g.name),
        h("div", { class: "sub" }, g.systemName)));

    // --- Personal game note ---
    const noteArea = h("textarea", {
      class: "table-note-input",
      rows: "4",
      maxlength: String(data.noteMax || 500),
      placeholder: t("Write a password, boss tip or next goal…"),
    });
    noteArea.value = data.note || "";
    const saveBtn = h("button", { class: "primary" }, t("Save note"));
    saveBtn.addEventListener("click", async () => {
      saveBtn.disabled = true;
      try {
        const res = await post("/api/table/note", { id: g.id, note: noteArea.value });
        noteArea.value = res.note || "";
        toast(t("Note saved"));
      } catch (e) {
        toast(e.message, true);
      }
      saveBtn.disabled = false;
    });
    const noteSection = h("section", { class: "table-card" },
      h("h2", {}, t("Notes")),
      noteArea,
      h("div", { class: "actions" }, saveBtn));

    // --- Manual viewer ---
    let manualSection = null;
    if (data.manual && data.manual.pages > 0) {
      let page = data.manual.page || 0;
      const total = data.manual.pages;
      const img = h("img", { class: "table-manual-img", alt: t("Game manual") });
      const counter = h("span", { class: "quiet table-page-count" });
      const prevBtn = h("button", {}, t("Previous"));
      const nextBtn = h("button", {}, t("Next"));
      const showPage = (p, sync) => {
        page = Math.max(0, Math.min(total - 1, p));
        img.src = "/api/table/manual?page=" + page + idParam;
        counter.textContent = t("Page {n} of {m}", { n: page + 1, m: total });
        prevBtn.disabled = page === 0;
        nextBtn.disabled = page >= total - 1;
        if (sync) {
          post("/api/table/note", { id: g.id, manualPage: page }).catch(() => {});
        }
      };
      prevBtn.addEventListener("click", () => showPage(page - 1, true));
      nextBtn.addEventListener("click", () => showPage(page + 1, true));
      showPage(page, false);
      manualSection = h("section", { class: "table-card" },
        h("h2", {}, t("Game manual")),
        h("div", { class: "table-manual-bar" }, prevBtn, counter, nextBtn),
        img);
    }

    // --- Text guide viewer ---
    let guideSection = null;
    if (data.guides && data.guides.length > 0) {
      const pre = h("pre", { class: "table-guide-text" }, t("Loading…"));
      const sel = h("select", { class: "table-guide-select", "aria-label": t("Guide") });
      for (const item of data.guides) {
        sel.append(h("option", { value: item.name }, item.name));
      }
      if (data.activeGuide && data.guides.some((x) => x.name === data.activeGuide)) {
        sel.value = data.activeGuide;
      }
      const loadGuide = async (name) => {
        pre.textContent = t("Loading…");
        try {
          const r = await fetch("/api/table/guide?name=" + encodeURIComponent(name) + idParam, { credentials: "same-origin" });
          if (!r.ok) {
            let msg = t("Could not load that guide.");
            const ct = r.headers.get("Content-Type") || "";
            if (ct.startsWith("application/json")) {
              const b = await r.json().catch(() => null);
              if (b && b.error) msg = b.error;
            }
            throw new Error(msg);
          }
          pre.textContent = await r.text();
        } catch (e) {
          pre.textContent = e.message;
        }
      };
      sel.addEventListener("change", () => loadGuide(sel.value));
      loadGuide(sel.value);
      guideSection = h("section", { class: "table-card" },
        h("h2", {}, t("Guide")),
        data.guides.length > 1 ? sel : null,
        pre);
    }

    // --- Upload guide (.txt / .md / .pdf) ---
    const fileInput = h("input", { type: "file", accept: ".txt,.md,.pdf", hidden: true });
    const uploadBtn = h("button", {}, t("Upload guide (.txt, .md, .pdf)"));
    const sendGuide = async (f, overwrite) => {
      const url = "/api/table/upload?name=" + encodeURIComponent(f.name) + idParam + (overwrite ? "&overwrite=1" : "");
      let r;
      try {
        r = await fetch(url, {
          method: "POST",
          credentials: "same-origin",
          headers: { "X-CSRF-Token": S.csrf || "" },
          body: f,
        });
      } catch (e) {
        throw new Error(t("The Pocket did not answer. Try again in a moment."));
      }
      const ct = r.headers.get("Content-Type") || "";
      const body = ct.startsWith("application/json") ? await r.json().catch(() => null) : null;
      return { status: r.status, ok: r.ok, body };
    };
    const uploadFile = async (f) => {
      if (!f) return;
      uploadBtn.disabled = true;
      try {
        let res = await sendGuide(f, false);
        if (res.status === 409 && res.body && res.body.exists) {
          if (!confirm(t("{s} is there already. Replace it?", { s: res.body.name || f.name }))) {
            uploadBtn.disabled = false;
            fileInput.value = "";
            return;
          }
          res = await sendGuide(f, true);
        }
        if (!res.ok) {
          throw new Error((res.body && res.body.error) || t("Something went wrong ({n}).", { n: res.status }));
        }
        toast(t("Guide uploaded"));
        await tableView(g.id);
      } catch (e) {
        toast(e.message, true);
        uploadBtn.disabled = false;
      }
      fileInput.value = "";
    };
    uploadBtn.addEventListener("click", () => fileInput.click());
    fileInput.addEventListener("change", () => uploadFile(fileInput.files && fileInput.files[0]));
    const uploadSection = h("section", { class: "table-card" },
      h("h2", {}, t("Add a guide")),
      h("p", { class: "quiet small" }, t("Drop a .txt, .md or scanned .pdf guide here to read it on your Pocket and phone.")),
      fileInput,
      h("div", { class: "actions" }, uploadBtn));
    uploadSection.addEventListener("dragover", (ev) => {
      ev.preventDefault();
      uploadSection.classList.add("table-drop-over");
    });
    uploadSection.addEventListener("dragleave", () => uploadSection.classList.remove("table-drop-over"));
    uploadSection.addEventListener("drop", (ev) => {
      ev.preventDefault();
      uploadSection.classList.remove("table-drop-over");
      const f = ev.dataTransfer && ev.dataTransfer.files && ev.dataTransfer.files[0];
      uploadFile(f);
    });

    view(head, noteSection, manualSection, guideSection, uploadSection);
  }

  window.PocketTable = { tableView };
})();
