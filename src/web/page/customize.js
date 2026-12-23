/* Themes & Bezels management for the web companion (`web::customize`). */
window.PocketCustomize = (() => {
  const pw = () => window.PocketWeb;
  const t = (s, v) => pw().t(s, v);

  async function uploadBinary(url, blob, contentType) {
    const { S } = pw();
    const res = await fetch(url, {
      method: "POST",
      headers: {
        "x-csrf-token": S.csrf || "",
        "content-type": contentType,
      },
      body: blob,
    });
    const data = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(data.error || t("Upload failed."));
    return data;
  }

  async function customizeView() {
    const { h, api, post, toast, view, size } = pw();
    const [themesData, framesData] = await Promise.all([
      api("/api/themes"),
      api("/api/frames"),
    ]);

    const slugInput = h("input", {
      type: "text",
      placeholder: "midnight-cedar",
      pattern: "[a-z0-9][a-z0-9_-]{0,47}",
      "aria-label": t("Theme slug"),
    });
    const jsonFile = h("input", { type: "file", accept: ".json,application/json" });
    const woodFile = h("input", { type: "file", accept: "image/png" });
    const wpFile = h("input", { type: "file", accept: "image/png" });
    const activateBox = h("input", { type: "checkbox", checked: true });
    const adjustNote = h("div", { class: "cust-note" });

    const uploadThemeBtn = h("button", {
      type: "button",
      class: "button primary",
      onclick: async () => {
        const slug = slugInput.value.trim().toLowerCase();
        if (!slug) { toast(t("Enter a theme slug first."), true); return; }
        const jf = jsonFile.files && jsonFile.files[0];
        if (!jf) { toast(t("Choose a theme JSON file."), true); return; }
        uploadThemeBtn.disabled = true;
        try {
          const act = activateBox.checked ? "1" : "0";
          const res = await uploadBinary(
            "/api/themes/upload?slug=" + encodeURIComponent(slug) + "&kind=json&activate=" + act,
            jf,
            "application/json",
          );
          if (woodFile.files && woodFile.files[0]) {
            await uploadBinary(
              "/api/themes/upload?slug=" + encodeURIComponent(slug) + "&kind=wood",
              woodFile.files[0],
              "image/png",
            );
          }
          if (wpFile.files && wpFile.files[0]) {
            await uploadBinary(
              "/api/themes/upload?slug=" + encodeURIComponent(slug) + "&kind=wallpaper",
              wpFile.files[0],
              "image/png",
            );
          }
          if (res.adjustments && res.adjustments.length) {
            toast(t("Theme saved with automatic contrast fixes."));
          } else {
            toast(t("Theme uploaded."));
          }
          customizeView();
        } catch (e) {
          toast(e.message, true);
          uploadThemeBtn.disabled = false;
        }
      },
    }, t("Upload theme"));

    const themeList = (themesData.themes || []).length
      ? h("ul", { class: "cust-list" },
          themesData.themes.map((th) =>
            h("li", { class: "cust-item" },
              h("div", {},
                h("span", { class: "cust-swatch" },
                  h("span", { class: "cust-dot", style: "background:" + th.preview.void }),
                  h("span", { class: "cust-dot", style: "background:" + th.preview.label }),
                  h("span", { class: "cust-dot", style: "background:" + th.preview.amber })),
                h("strong", {}, th.name),
                th.active ? h("span", { class: "quiet small" }, " (" + t("Active") + ")") : null,
                h("div", { class: "quiet small" }, [
                  th.slug,
                  th.hasWood ? t("Custom wood") : null,
                  th.hasWallpaper ? t("Wallpaper") : null,
                ].filter(Boolean).join(" · "))),
              h("button", {
                type: "button",
                class: "button small",
                onclick: async () => {
                  try {
                    await post("/api/themes/delete", { slug: th.slug });
                    toast(t("Theme removed."));
                    customizeView();
                  } catch (e) {
                    toast(e.message, true);
                  }
                },
              }, t("Delete")))))
      : h("p", { class: "quiet small" }, t("No custom themes uploaded yet."));

    const sysSelect = h("select", { "aria-label": t("Console") },
      (framesData.systems || []).map((s) => h("option", { value: s.id }, s.name)));
    const bezelFile = h("input", { type: "file", accept: "image/png" });
    const uploadBezelBtn = h("button", {
      type: "button",
      class: "button primary",
      onclick: async () => {
        const bf = bezelFile.files && bezelFile.files[0];
        if (!bf) { toast(t("Choose a bezel PNG file."), true); return; }
        uploadBezelBtn.disabled = true;
        try {
          await uploadBinary(
            "/api/frames/upload?system=" + encodeURIComponent(sysSelect.value) + "&pack=custom",
            bf,
            "image/png",
          );
          toast(t("Bezel uploaded."));
          customizeView();
        } catch (e) {
          toast(e.message, true);
          uploadBezelBtn.disabled = false;
        }
      },
    }, t("Upload bezel"));

    const frameList = (framesData.frames || []).length
      ? h("ul", { class: "cust-list" },
          framesData.frames.map((fr) =>
            h("li", { class: "cust-item" },
              h("div", {},
                h("strong", {}, fr.systemName + " (" + fr.pack + ")"),
                h("div", { class: "quiet small" }, [
                  fr.width + "x" + fr.height,
                  fr.hole ? t("Window") + " " + fr.hole[2] + "x" + fr.hole[3] : null,
                  size(fr.bytes),
                ].filter(Boolean).join(" · "))),
              h("button", {
                type: "button",
                class: "button small",
                onclick: async () => {
                  try {
                    await post("/api/frames/delete", { pack: fr.pack, system: fr.system });
                    toast(t("Bezel removed."));
                    customizeView();
                  } catch (e) {
                    toast(e.message, true);
                  }
                },
              }, t("Delete")))))
      : h("p", { class: "quiet small" }, t("No custom bezels uploaded yet."));

    view(
      h("a", { class: "back", href: "#/more" }, t("More")),
      h("h2", {}, t("Themes & bezels")),
      h("div", { class: "cust-grid" },
        h("section", { class: "cust-card" },
          h("h3", {}, t("Custom themes")),
          h("p", { class: "quiet small" }, t("Upload a JSON colour theme with optional wood texture and wallpaper PNGs. Low contrast text is adjusted automatically.")),
          themeList,
          h("div", { class: "cust-form" },
            h("div", { class: "cust-row" }, h("label", {}, t("Theme slug")), slugInput),
            h("div", { class: "cust-row" }, h("label", {}, "theme.json"), jsonFile),
            h("div", { class: "cust-row" }, h("label", {}, t("Optional wood PNG")), woodFile),
            h("div", { class: "cust-row" }, h("label", {}, t("Optional wallpaper PNG")), wpFile),
            h("label", { class: "cust-row" }, activateBox, t("Activate right away")),
            h("div", { class: "cust-row" }, uploadThemeBtn),
            adjustNote)),
        h("section", { class: "cust-card" },
          h("h3", {}, t("Community bezels")),
          h("p", { class: "quiet small" }, t("Upload a transparent PNG bezel for a console. The gameplay window is detected automatically.")),
          frameList,
          h("div", { class: "cust-form" },
            h("div", { class: "cust-row" }, h("label", {}, t("Console")), sysSelect),
            h("div", { class: "cust-row" }, h("label", {}, t("Bezel PNG")), bezelFile),
            h("div", { class: "cust-row" }, uploadBezelBtn)))));
  }

  return { customizeView };
})();
