//! Part of the pocket-ui binary: Auto-Dock mode (`pocket_ui::dock_mode`), non-destructive TV profile
//! overlay transitions, live controller P1 sync, and Settings › Screen & sound › TV dock mode.

use pocket_ui::control;
use pocket_ui::dock_mode::{DisplaySource, DockAudio, HandheldSnapshot, TvDisplay};
use pocket_ui::gfx::Canvas;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::players::{self, EffectiveOrderWriter};
use pocket_ui::settings_values as values;
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{App, SettingsPage, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD};

/// The row name in Settings › Screen & sound.
pub(crate) const SETTINGS_NAME: &str = "TV dock mode";
/// The row description in Settings › Screen & sound.
pub(crate) const SETTINGS_LINE: &str = "Switch to a TV profile when plugged into a TV or monitor, keeping your handheld settings untouched.";
/// Pill badge shown in Settings while the TV profile overlay is active.
pub(crate) const TV_PROFILE_BADGE: &str = "TV profile";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Row {
    AutoDock,
    ExternalP1,
    CouchText,
    TvTheme,
    TvFrames,
    SafeMargin,
    Audio,
}

impl Row {
    fn label(self) -> &'static str {
        match self {
            Row::AutoDock => "Auto-dock on TV",
            Row::ExternalP1 => "External controller as Player 1",
            Row::CouchText => "Larger text on TV",
            Row::TvTheme => "TV layout",
            Row::TvFrames => "TV screen frames",
            Row::SafeMargin => "TV safe area",
            Row::Audio => "TV audio",
        }
    }

    fn describe(self) -> &'static str {
        match self {
            Row::AutoDock => "Automatically switches to your TV profile when plugged into a TV or monitor. Unplugging restores your handheld settings.",
            Row::ExternalP1 => "Makes a connected wireless or USB controller Player 1 on TV. Built-in controls take over if none is connected.",
            Row::CouchText => "Uses larger couch text when playing on a TV so menus stay easy to read from across the room.",
            Row::TvTheme => "Shelf layout used while docked on a TV. Your handheld layout stays unchanged.",
            Row::TvFrames => "Screen frames used while docked on a TV. Your handheld frame setting stays unchanged.",
            Row::SafeMargin => "Adds an edge margin for TVs that trim the outer picture.",
            Row::Audio => "Sends sound to the TV when supported. Headphones and wireless audio always keep priority.",
        }
    }
}

fn rows() -> &'static [Row] {
    const ROWS: &[Row] = &[
        Row::AutoDock,
        Row::ExternalP1,
        Row::CouchText,
        Row::TvTheme,
        Row::TvFrames,
        Row::SafeMargin,
        Row::Audio,
    ];
    // Android, BaseOS and PaperPlane route audio themselves. Only offer the PipeWire policy where it applies.
    if pocket_ui::device::android_profile() || pocket_ui::device::launcher_switches_tv() {
        &ROWS[..ROWS.len() - 1]
    } else {
        ROWS
    }
}

impl App {
    /// True while Auto-Dock's non-destructive TV profile overlay is active.
    pub(crate) fn dock_active(&self) -> bool {
        self.dock.is_active(&self.dock_cfg)
    }

    /// The untouched handheld values that `save_settings` must write to disk so docking never mutates handheld settings.
    pub(crate) fn dock_saved_handheld(&self) -> HandheldSnapshot {
        let current = HandheldSnapshot {
            theme: self.kids_saved_settings().0,
            text_size: pocket_ui::type_scale::get(),
            frames: self.frames,
        };
        self.dock.handheld_to_save(current)
    }

    /// Short value shown on the `TV dock mode` row in Settings › Screen & sound.
    pub(crate) fn dock_list_value(&self) -> String {
        if self.dock_active() {
            "On TV".to_string()
        } else {
            values::on_off(self.dock_cfg.auto_dock).to_string()
        }
    }

    /// Applies an external display transition (Sway, KWin, or Android) atomically and non-destructively.
    pub(crate) fn apply_dock_transition(&mut self, tv: Option<TvDisplay>) {
        let current = HandheldSnapshot {
            theme: self.kids_saved_settings().0,
            text_size: pocket_ui::type_scale::get(),
            frames: self.frames,
        };
        let prev_theme = self.theme;
        let prev_text = pocket_ui::type_scale::get();
        let prev_couch = pocket_ui::type_scale::couch_mode();
        let prev_safe = pocket_ui::tv_mode::dock_safe_margin();

        let tr = self.dock.update(tv, &self.dock_cfg, current);
        let eff = tr.effective;

        pocket_ui::dock_mode::set_dock_active(eff.docked_active);
        pocket_ui::dock_mode::set_dock_audio_auto(self.dock_cfg.audio.is_auto());
        pocket_ui::type_scale::set_couch_mode(eff.couch_mode);
        pocket_ui::tv_mode::set_dock_safe_margin(eff.safe_margin_percent);
        pocket_ui::type_scale::set(eff.text_size);
        self.frames = eff.frames;
        if !self.kids_live() {
            self.theme = eff.theme;
        }
        self.sleep.set_dock_screen_off_min(eff.docked_active.then(|| self.dock_cfg.effective_sleep_secs()));

        // Invalidate layout, shelf scale, and glyph caches whenever dock state or visual parameters change
        // so no sprite or label stays at the previous handheld/TV scale.
        if tr.active_changed()
            || tr.display_changed
            || self.theme != prev_theme
            || eff.text_size != prev_text
            || eff.couch_mode != prev_couch
            || eff.safe_margin_percent != prev_safe
        {
            if let Some(w) = &self.window {
                let (_, h) = super::page_size(w);
                pocket_ui::media::set_shelf_scale(h as i32);
            }
            self.cases_look_changed();
            self.look_previews = None;
            self.text.prewarm();
            if self.theme != prev_theme {
                self.rebuild();
            }
            self.request_redraw();
        }

        if tr.active_changed() || tr.display_changed {
            self.dock_sync_players();
        }
    }

    /// Re-applies the TV profile overlay after a row in `TV dock mode` changed.
    fn dock_refresh_after_edit(&mut self) {
        pocket_ui::dock_mode::set_dock_audio_auto(self.dock_cfg.audio.is_auto());
        let tv = self.dock.tv().cloned();
        self.apply_dock_transition(tv);
        self.dock_sync_players();
        self.save_settings();
    }

    /// The TV profile from settings that were just read again. On a TV it is in use at once, and what the settings say of the
    /// handheld's own look (`App` has taken it over by now) is what comes back when the TV goes.
    pub(crate) fn dock_take_config(&mut self, settings: &pocket_ui::settings::Settings) {
        self.dock_cfg = settings.dock.clone();
        let tv = self.dock.tv().cloned();
        self.dock.forget_handheld();
        self.apply_dock_transition(tv);
    }

    /// Syncs `/tmp/pocket-core.effective-players.json` off the UI thread and notifies any running `pocket-core`
    /// game so external BT/USB controllers promote to Player 1 live while docked (with Zero-Lockout fallback)
    /// and revert cleanly to built-in controls on undock, without ever mutating `<data>/players.json`.
    pub(crate) fn dock_sync_players(&self) {
        #[cfg(target_os = "linux")]
        {
            let prefer_external = self.dock.prefer_external_p1(&self.dock_cfg);
            let manual = self.dock.manual_players_override();
            if manual && self.dock_active() {
                return;
            }
            let data_dir = self.data_dir.clone();
            let running = self.running.as_ref().is_some_and(|r| r.hosted());
            let notify: Option<Box<dyn FnOnce() + Send>> = running.then(|| {
                Box::new(|| {
                    control::pocket_core(players::COMMAND);
                }) as Box<dyn FnOnce() + Send>
            });
            EffectiveOrderWriter::global().submit_dock_auto(data_dir, prefer_external, notify);
        }
    }

    /// Opens Settings › Screen & sound › TV dock mode.
    pub(crate) fn open_dock_mode(&mut self) -> Option<SettingsPage> {
        Some(SettingsPage::DockMode(0))
    }

    /// Handles input on Settings › Screen & sound › TV dock mode.
    pub(crate) fn dock_mode_input(&mut self, sel: usize, b: Button) -> Option<SettingsPage> {
        let list = rows();
        let sel = sel.min(list.len() - 1);
        let forward = match b {
            Button::Up => return Some(SettingsPage::DockMode((sel + list.len() - 1) % list.len())),
            Button::Down => return Some(SettingsPage::DockMode((sel + 1) % list.len())),
            Button::Left => false,
            Button::Right => true,
            b if b == CONFIRM => true,
            b if b == CANCEL => return Some(SettingsPage::List(super::settings_row(SETTINGS_NAME))),
            _ => return Some(SettingsPage::DockMode(sel)),
        };
        let before = self.dock_cfg.clone();
        match list[sel] {
            Row::AutoDock => self.dock_cfg.auto_dock = !self.dock_cfg.auto_dock,
            Row::ExternalP1 => self.dock_cfg.external_controller_p1 = !self.dock_cfg.external_controller_p1,
            Row::CouchText => self.dock_cfg.couch_text = !self.dock_cfg.couch_text,
            Row::TvTheme => self.dock_cfg.cycle_tv_theme(forward),
            Row::TvFrames => self.dock_cfg.cycle_tv_frames(forward),
            Row::SafeMargin => self.dock_cfg.cycle_safe_margin(forward),
            Row::Audio => {
                self.dock_cfg.audio = self.dock_cfg.audio.toggled();
                #[cfg(target_os = "linux")]
                if self.dock.tv().is_some_and(|t| t.sound) && self.dock_cfg.audio == DockAudio::Auto {
                    let running = self.running.as_ref().is_some_and(|r| r.hosted());
                    std::thread::spawn(move || {
                        let _ = pocket_ui::audio_route::route_hdmi_on_dock(true, true, "dock-settings-toggle");
                        if running {
                            control::pocket_core("audio-route");
                        }
                    });
                }
            }
        }
        if self.dock_cfg != before {
            self.dock_refresh_after_edit();
        }
        Some(SettingsPage::DockMode(sel))
    }

    fn dock_row_value(&self, row: Row) -> String {
        match row {
            Row::AutoDock => values::on_off(self.dock_cfg.auto_dock).to_string(),
            Row::ExternalP1 => values::on_off(self.dock_cfg.external_controller_p1).to_string(),
            Row::CouchText => values::on_off(self.dock_cfg.couch_text).to_string(),
            Row::TvTheme => self.dock_cfg.tv_theme_label().to_string(),
            Row::TvFrames => self.dock_cfg.tv_frames_label().to_string(),
            Row::SafeMargin => self.dock_cfg.safe_margin_label().to_string(),
            Row::Audio => self.dock_cfg.audio.label().to_string(),
        }
    }

    /// Draws the subtle `TV profile` badge inside the Settings header when docked.
    /// Uses crisp Retro pixel corners in Retro style to match the Retro status frame, and a pill in Barlow.
    pub(crate) fn paint_tv_profile_badge(&mut self, c: &mut Canvas, right_x: i32) -> i32 {
        if !self.dock_active() {
            return right_x;
        }
        let font = 24u32;
        let pad_x = 18;
        let pill_h = pocket_ui::kit::chrome(42, c.h).max(pocket_ui::type_scale::px(font) as i32 + 12);
        let pill_w = self.text.width(Face::Body, font, TV_PROFILE_BADGE) + 2 * pad_x;
        let x = right_x - 14 - pill_w;
        let top = pocket_ui::kit::header_top(c.h) + (pocket_ui::kit::header_pill(c.h) - pill_h) / 2;
        let base = top + pill_h / 2 + pocket_ui::type_scale::mid(font);
        if pocket_ui::retro::on() {
            c.round_rect(x, top, pill_w, pill_h, 4, pal().select);
        } else {
            c.round_rect(x, top, pill_w, pill_h, pill_h / 2, pal().select);
        }
        self.text.draw(c, Face::Body, font, x + pad_x, base, pal().ink, TV_PROFILE_BADGE);
        x
    }

    /// Paints Settings › Screen & sound › TV dock mode.
    pub(crate) fn paint_dock_mode(&mut self, c: &mut Canvas, sel: usize) {
        c.clear(pal().void);
        let (pad, row, font) = (NU_PAD, pocket_ui::type_scale::row(66, 36), 36u32);
        self.sheet_header(c, SETTINGS_NAME);
        let (top, right) = (pocket_ui::kit::header_bottom(c.h) + 12, c.w - pad);
        let list = rows();
        let sel = sel.min(list.len() - 1);

        let hints: &[(&str, &str)] = &[("B", "Back"), ("< >", "Change")];
        let hints_at = c.w - NU_PAD - pocket_ui::kit::pill_width(&mut self.text, (c.w, c.h), hints);
        let desc = list[sel].describe();
        let (footer_top, _) = pocket_ui::kit::footer_top(&mut self.text, desc, c.w, c.h, hints_at, 4);
        let list_bottom = (footer_top - 12).max(top + row);
        let visible = ((list_bottom - top) / row).max(1) as usize;
        let scroll = if list.len() <= visible {
            0
        } else {
            sel.saturating_sub(visible / 2).min(list.len() - visible)
        };

        for (slot, &r) in list.iter().skip(scroll).take(visible).enumerate() {
            let i = scroll + slot;
            let y = top + slot as i32 * row;
            self.hits.row(Area::new(pad, y, right - pad, row), i);
            let base = y + row / 2 + pocket_ui::type_scale::mid(font);
            let v = self.dock_row_value(r);
            let shown = if i == sel { format!("‹ {v} ›") } else { v };
            let vx = right - NU_BTN_PAD;
            let vw = self.text.width(Face::Body, font, &shown);
            let name_room = (vx - vw - 24 - (pad + NU_BTN_PAD)).max(80);
            let name = self.text.fit(Face::Body, font, r.label(), name_room);
            if i == sel {
                pocket_ui::kit::selection(c, pad, y, right - pad, row);
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, pal().ink, &name);
            } else {
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, pal().text, &name);
            }
            pocket_ui::kit::row_value(c, &mut self.text, font, vx, base, &shown, i == sel);
            if i == sel {
                let aw = self.text.width(Face::Body, font, "‹ ") + 24;
                self.hits.button(Area::new(vx - vw - 24, y, aw, row), Button::Left);
                self.hits.button(Area::new(vx - aw + 24, y, aw, row), Button::Right);
            }
        }
        self.hits.list(sel, list.len(), 0.0, row as f32);

        pocket_ui::kit::footer_text(c, &mut self.text, desc, hints_at, 4, pal().text);
        self.nu_hints(c, hints);
    }

    /// Snapshot states for visual QA:
    /// - `dock-mode[:<row>][:docked]` -> Settings › Screen & sound › TV dock mode
    /// - `dock-cabinet[:safe3|:safe5]` -> Docked 16:9 TV Cabinet with Couch UI active
    /// - `dock-settings[:<group>]` -> Docked Settings showing the `TV profile` badge
    pub(crate) fn dock_mode_snapshot(&mut self, state: &str) -> bool {
        if let Some(rest) = state.strip_prefix("dock-mode") {
            if !rest.is_empty() && !rest.starts_with(':') {
                return false;
            }
            let parts: Vec<&str> = rest.trim_start_matches(':').split(':').filter(|s| !s.is_empty()).collect();
            let row = parts.first().and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
            if parts.iter().any(|&p| p == "docked") {
                self.apply_dock_transition(Some(TvDisplay {
                    name: "DP-1".into(),
                    w: 1920,
                    h: 1080,
                    mhz: 60_000,
                    sound: true,
                    source: DisplaySource::Sway,
                }));
            }
            self.settings_page = Some(SettingsPage::DockMode(row));
            return true;
        }
        if let Some(rest) = state.strip_prefix("dock-cabinet") {
            if !rest.is_empty() && !rest.starts_with(':') {
                return false;
            }
            let tag = rest.trim_start_matches(':');
            if tag == "safe3" {
                self.dock_cfg.safe_margin_percent = 3;
            } else if tag == "safe5" {
                self.dock_cfg.safe_margin_percent = 5;
            }
            self.apply_dock_transition(Some(TvDisplay {
                name: "DP-1".into(),
                w: 1920,
                h: 1080,
                mhz: 60_000,
                sound: true,
                source: DisplaySource::Sway,
            }));
            self.settings_page = None;
            return true;
        }
        if let Some(rest) = state.strip_prefix("dock-settings") {
            if !rest.is_empty() && !rest.starts_with(':') {
                return false;
            }
            let group = rest.trim_start_matches(':').parse::<usize>().ok();
            self.apply_dock_transition(Some(TvDisplay {
                name: "DP-1".into(),
                w: 1920,
                h: 1080,
                mhz: 60_000,
                sound: true,
                source: DisplaySource::Sway,
            }));
            let target = match group {
                Some(2) | None => super::settings_row(SETTINGS_NAME),
                Some(g) => super::app_settings_groups::rows(g.min(super::SETTINGS_GROUPS.len() - 1))
                    .first()
                    .copied()
                    .unwrap_or(0),
            };
            self.settings_page = Some(SettingsPage::List(target));
            return true;
        }
        false
    }
}

#[cfg(all(test, feature = "brick"))]
#[test]
fn dock_mode_settings_on_framebuffer_hosts() {
    use super::app_settings_groups::{group_of, rows as settings_rows};

    const CHILD: &str = "POCKETUI_TEST_DOCK_SETTINGS";
    if std::env::var_os(CHILD).is_some() {
        let fb = br#"[{"name":"FB-0","active":true,"current_mode":{"width":1280,"height":720}}]"#;
        assert!(pocket_ui::display_out::Screens::from_outputs(pocket_ui::display_out::parse_outputs(fb)).shown_tv().is_none());
        let row = super::settings_row(SETTINGS_NAME);
        let offered = matches!(std::env::var("POCKETUI_HOST").as_deref(), Ok("baseos" | "paperplane"));
        assert_eq!(settings_rows(group_of(row)).contains(&row), offered);
        // The start script sends the sound to the TV. PipeWire systems keep the choice.
        let mut expected = vec![Row::AutoDock, Row::ExternalP1, Row::CouchText, Row::TvTheme, Row::TvFrames, Row::SafeMargin];
        if !offered {
            expected.push(Row::Audio);
        }
        assert_eq!(rows(), expected);
        return;
    }
    for (host, device) in [("baseos", "rg35xx-sp"), ("paperplane", "rg35xx-sp"), ("darkos", "darkos-rgb30"), ("", "brick")] {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "app_dock_mode::dock_mode_settings_on_framebuffer_hosts"])
            .env(CHILD, "1").env("POCKETUI_HOST", host).env("POCKETUI_DEVICE", device)
            .env_remove("POCKETUI_TV_OUTPUT")
            .output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && stdout.contains("1 passed"), "{device}: {stdout}{}", String::from_utf8_lossy(&out.stderr));
    }
}
