//! Signed channel reads run on a worker; Android streams and installs the verified APK offer.
use super::*;
use pocket_ui::{update_channel::{self, Manifest}, update_hint};

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct Status { phase: String, bytes: u64, total: u64, message: String, cancellable: bool }

fn fetch(url: &str) -> Result<Manifest, String> {
    update_channel::android_fetch(url)
}
impl App {
    pub(crate) fn update_check(&mut self, automatic: bool) {
        if self.update_receiver.is_some() { return; }
        self.ui.updates.checking = true;
        self.ui.updates.phase.clear();
        self.ui.updates.message.clear();
        let (send, receive) = mpsc::channel();
        self.update_receiver = Some(receive);
        self.update_automatic = automatic;
        let url = self.update_url.clone();
        std::thread::spawn(move || { let _ = send.send(fetch(&url)); });
        self.redraw();
    }
    pub(crate) fn maybe_dispatch_usage_ping(&self) {
        let built = update_hint::built_unix();
        let now_unix = update_hint::unix_now();
        let mock = std::env::var_os("POCKETUI_MOCK").is_some();
        let target = update_hint::current_usage_target();
        let Some(ping_url) = update_hint::usage_request(
            &self.update_url,
            update_hint::current_expected_public_channel(),
            false,
            update_channel::android_is_release_apk(),
            mock,
            &self.ui.updates.version,
            &target,
            &self.ui.updates.hint,
            now_unix,
            built,
        ) else {
            return;
        };
        update_hint::dispatch_usage_ping(
            data_dir(),
            std::sync::Arc::clone(&self.usage_allowed),
            ping_url,
            built,
            update_channel::android_usage_ping,
        );
    }
    pub(crate) fn update_install(&mut self) {
        let Some(release) = self.ui.updates.available() else { self.ui.updates.phase.clear(); return; };
        let request = serde_json::json!({ "urls": release.download_urls(&self.update_url), "version": release.version, "sha256": release.sha256, "size": release.size });
        // Starting the worker is cheap. Android owns the session and returns status on subsequent looks.
        let _ = bridge("updateStart", &[&request.to_string()]);
        self.redraw();
    }
    pub(crate) fn updates_tick(&mut self) {
        if let Some(result) = self.update_receiver.as_ref().and_then(|r| r.try_recv().ok()) {
            self.update_receiver = None;
            let ok = result.is_ok();
            if !self.update_automatic || !self.ui.updates.hint.off {
                self.update_failures = if ok { 0 } else { self.update_failures.saturating_add(1) };
                self.update_after = Instant::now() + if ok { update_hint::EVERY } else { update_hint::retry_after(self.update_failures) };
                self.ui.updates_checked(result);
                if ok { self.maybe_dispatch_usage_ping(); }
            } else { self.ui.updates.checking = false; }
            self.redraw();
        }
        if !self.ui.updates.phase.is_empty() {
            if let Ok(status) = serde_json::from_str::<Status>(&bridge("updateStatus", &[])) {
                let u = &mut self.ui.updates;
                if u.phase != status.phase || u.bytes != status.bytes || u.message != status.message || u.cancellable != status.cancellable {
                    u.phase = status.phase; u.bytes = status.bytes; u.total = status.total; u.message = status.message; u.cancellable = status.cancellable;
                    self.redraw();
                }
            }
        }
        if Instant::now() < self.update_after || !self.ui.prefs.onboarding_done { return; }
        let facts = update_hint::Facts {
            auto: !self.ui.updates.hint.off,
            game: self.insert.is_some() || self.window.is_none(),
            busy: self.ui.updates.busy(),
            wifi: self.ui.wifi_ready,
            idle: self.update_idle.elapsed() >= update_hint::IDLE_FOR,
            shelf_free: self.ui.screen == ui::Screen::Library,
            ..Default::default()
        };
        if update_hint::step(facts) == update_hint::Step::Look { self.update_check(true); }
    }
}
