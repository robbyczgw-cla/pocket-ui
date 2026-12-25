// The network request belongs to one card. Leave the other form (and a new page) alone.
window.PocketAccounts = (() => {
  function card(service, title, state, signedOut = false) {
    const { h, post, t } = window.PocketWeb;
    const active = state.signed_in;
    const pictures = service === "screenscraper";
    const off = pictures && !state.enabled;
    const form = h(off && !active ? "section" : "form", {
      class: "account", "aria-label": title, "data-enabled": pictures ? String(!off) : null,
    }, h("h3", {}, title));
    if (off) {
      form.append(h("p", { class: "quiet" }, t("ScreenScraper is off. To turn it on, open {s} on your handheld.", {
        s: [t("Settings"), t("Games"), t("Box art & downloads")].join(" → "),
      })));
      if (!active) {
        if (signedOut) form.append(h("p", { class: "ok", role: "status" }, t("Signed out")));
        return form;
      }
    }
    form.autocomplete = "off";
    const button = h("button", { type: "submit", class: active ? "" : "primary" }, active ? t("Sign out") : t("Sign in"));
    const error = h("p", { class: "alert", role: "alert", hidden: true });
    let username, password;
    if (active) {
      form.append(h("p", { class: "ok" }, t("Signed in as {s}", { s: state.display_name || state.username })));
    } else {
      if (signedOut) form.append(h("p", { class: "ok" }, t("Signed out")));
      username = h("input", { type: "text", required: true, autocomplete: "off", autocapitalize: "none", spellcheck: "false" });
      password = h("input", { type: "password", required: true, autocomplete: "off" });
      form.append(h("label", {}, t("Username"), username), h("label", {}, t("Password"), password));
    }
    form.append(error, button);
    form.addEventListener("submit", async (event) => {
      event.preventDefault();
      if (button.disabled) return;
      error.hidden = true;
      const label = button.textContent;
      button.disabled = true;
      button.textContent = active ? t("Signing out…") : t("Signing in…");
      if (!active) username.disabled = password.disabled = true;
      try {
        const next = await post("/api/accounts/" + service + (active ? "/logout" : ""),
          active ? {} : { username: username.value, password: password.value });
        if (password) password.value = "";
        const updated = card(service, title, next[service], active);
        form.replaceWith(updated);
        updated.querySelector("input, button")?.focus({ preventScroll: true });
      } catch (e) {
        button.disabled = false;
        button.textContent = label;
        if (!active) {
          username.disabled = password.disabled = false;
          password.value = "";
          password.focus();
        }
        if (pictures && e.status === 409 && e.disabled) {
          form.replaceWith(card(service, title, { ...state, enabled: false }));
          return;
        }
        error.textContent = e.playing ? t("A game is running. The lists wait until it ends.")
          : e.status === 429 ? t("Another sign-in is in progress.")
          : pictures && e.status === 503 ? t(e.message)
          : e.status === 400 ? t("Check your username and password.")
          : e.status === 409 ? t("Could not save the account change.")
          : t("Could not connect. Try again later.");
        error.hidden = false;
      }
    });
    return form;
  }

  async function accounts() {
    const { h, api, t } = window.PocketWeb;
    const data = await api("/api/accounts");
    return h("section", { class: "accounts" },
      h("h2", {}, t("Accounts")),
      h("p", { class: "quiet" }, t("Wi-Fi sign-ins are unencrypted. Only use a network you trust.")),
      h("div", { class: "account-grid" },
        card("retroachievements", "RetroAchievements", data.retroachievements),
        data.screenscraper.available && card("screenscraper", "ScreenScraper", data.screenscraper)));
  }

  // A change on the handheld only replaces this card. Keep the other form and its focus intact.
  accounts.refresh = async (enabled) => {
    const current = document.querySelector(".account[data-enabled]");
    if (!current || current.dataset.enabled === String(enabled) || current.querySelector("button:disabled")) return;
    const { screenscraper } = await window.PocketWeb.api("/api/accounts");
    if (current.isConnected && !current.querySelector("button:disabled")) {
      const password = current.querySelector("input[type=password]");
      if (password) password.value = "";
      current.replaceWith(card("screenscraper", "ScreenScraper", screenscraper));
    }
  };
  return accounts;
})();
