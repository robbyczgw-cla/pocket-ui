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

  function rommCard(state, mode = "view") {
    const { h, api, post, t } = window.PocketWeb;
    const info = h("div", {}, h("h3", {}, "RomM"));
    const controls = h("div");
    const form = h("form", { class: "account romm", "aria-label": "RomM", autocomplete: "off" }, info, controls);
    const error = h("p", { class: "alert", role: "alert", hidden: true });
    const button = (text, onclick) => h("button", { type: "button", onclick }, text);
    const action = (...kids) => h("div", { class: "romm-actions" }, kids);
    const replace = (next, edit) => form.replaceWith(rommCard(next, edit));
    const showError = (text) => {
      error.textContent = text;
      error.hidden = false;
    };
    let busy = false;
    async function send(path, data = {}) {
      if (busy) return;
      busy = true;
      error.hidden = true;
      for (const b of form.querySelectorAll("button")) b.disabled = true;
      try {
        const next = await post("/api/accounts/romm" + path, data);
        // If a sync changed the count, show the new total and ask again.
        replace(next.romm, path === "/logout" && next.romm.signed_in ? "logout" : "view");
      } catch (e) {
        busy = false;
        for (const b of form.querySelectorAll("button")) b.disabled = false;
        showError(e.playing ? t("A game is running. The lists wait until it ends.")
          : e.status === 429 ? t("Another sign-in is in progress.")
          : e.status === 400 ? t("Type the server's name or address, e.g. 192.0.2.10:8080.")
          : e.status === 409 ? t("Could not save the account change.")
          : t("Could not connect. Try again later."));
      }
    }
    const warning = () => {
      if (state.pending) info.append(h("p", { role: "status" },
        t("Pending uploads: {s}. If you sign out or switch accounts, these saves stay on this Pocket only.", { s: state.pending })));
    };
    const pair = state.pairing;
    const legacy = ["old", "code"].includes(state.error);
    if (pair || state.finishing) {
      const progress = pair ? (pair.code ? t("Waiting for approval") : t("Connecting"))
        : state.finishing === "cancelled" ? t("Pairing stopped.") : t("Saving…");
      info.append(h("p", { role: "status" }, progress));
      if (pair) {
        info.append(h("p", { class: "quiet" }, pair.server));
        if (pair.code) {
          controls.append(h("strong", { class: "romm-code" }, pair.code),
            h("a", { class: "button primary", href: pair.url, target: "_blank", rel: "noopener noreferrer" }, t("Open RomM to approve")));
        }
        controls.append(button(t("Cancel"), () => send("/cancel")));
      }
      // A new page owns its own poll. Leave the other cards and their focus alone.
      async function poll() {
        if (!form.isConnected) return;
        try {
          const next = (await api("/api/accounts")).romm;
          if (!busy && JSON.stringify(next) !== JSON.stringify(state)) return replace(next);
          if (!busy) error.hidden = true;
        } catch (e) {
          if (e.playing) return;
          showError(t("The Pocket did not answer. Try again in a moment."));
        }
        setTimeout(poll, 1200);
      }
      setTimeout(poll, 800);
    } else if (mode === "logout" && state.signed_in) {
      info.append(h("p", {}, state.username || state.server),
        h("p", { class: "quiet" }, t("Signing out clears the game list and unfinished downloads. Your games and saves stay here.")));
      warning();
      controls.append(action(button(t("Cancel"), () => replace(state)),
        button(t("Confirm sign out"), () => send("/logout", { confirm: true, pending: state.pending || 0 }))));
    } else if (state.signed_in && mode === "view" && !state.error) {
      info.append(h("p", { class: "ok", role: "status" }, state.username ? t("Signed in as {s}", { s: state.username }) : t("Paired")),
        h("p", { class: "quiet" }, state.server));
      if (!state.saves) controls.append(h("p", { class: "quiet" }, t("Pair again by QR code to sync saves (RomM 5.0 and newer).")));
      controls.append(action(button(t("Pair again"), () => replace(state, "pair")), button(t("Sign out"), () => replace(state, "logout"))));
    } else {
      if (state.signed_in) warning();
      const address = h("input", { type: "text", inputmode: "url", required: true, autocomplete: "off", autocapitalize: "none",
        spellcheck: "false", placeholder: "https://romm.example.com", value: state.attempt || state.server });
      const code = h("input", { type: "text", required: true, pattern: "[a-zA-Z0-9]{8}", maxlength: "8", autocomplete: "one-time-code" });
      if (legacy) {
        info.append(h("p", { class: "quiet" }, state.attempt), h("p", {}, t("In RomM: your profile › Client API Tokens › Pair. Type the 8-digit code it shows.")),
          h("p", { class: "quiet" }, t("This code only gives read access. To sync saves, pair with RomM 5.0 or later.")));
        controls.append(h("label", {}, t("Pairing code"), code));
      } else {
        info.append(h("p", { class: "quiet" }, t("Enter your server address, then approve this Pocket in RomM.")));
        controls.append(h("label", {}, t("RomM server"), address));
      }
      const submit = h("button", { class: "primary", type: "submit" }, legacy ? t("Pair with a code") : t("Pair with RomM"));
      controls.append(action(submit, (state.signed_in || state.error) &&
        button(t("Cancel"), () => state.error ? send("/cancel") : replace(state))));
      form.addEventListener("submit", (event) => {
        event.preventDefault();
        send("", legacy ? { server: state.attempt, code: code.value } : { server: address.value.trim() });
      });
      if ((state.error && !legacy) || state.error === "code") {
        const errors = {
          denied: t("The pairing was declined in RomM."),
          expired: t("The code ran out before it was approved. Try again."),
          code: t("RomM didn't accept that code. Codes work once and for 5 minutes: make a new one."),
          address: t("That address answers, but not as a RomM server. Check the address."),
          unreachable: t("Can't reach your RomM server. Check Wi-Fi and that the server is on."),
          owner: t("Can't verify the account. Sync pending saves first, or sign out to keep them only here."),
          access: t("Your RomM account may not do this. Ask the server's owner for access."),
          save: t("Could not save the account change."),
        };
        showError(errors[state.error] || t("Could not connect. Try again later."));
        if (state.error === "owner" && state.signed_in) {
          controls.append(button(t("Sign out"), () => replace(state, "logout")));
        }
      }
    }
    controls.append(error);
    return form;
  }

  async function accounts() {
    const { h, api, t } = window.PocketWeb;
    const data = await api("/api/accounts");
    return h("section", { class: "accounts" },
      h("h2", {}, t("Accounts")),
      h("p", { class: "quiet" }, t("Wi-Fi sign-ins are unencrypted. Only use a network you trust.")),
      h("div", { class: "account-grid" },
        data.romm?.available && rommCard(data.romm),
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
