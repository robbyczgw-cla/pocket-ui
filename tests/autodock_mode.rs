//! End-to-end behavioral integration tests for Auto-Dock mode (Handheld <-> TV):
//! - Non-destructive TV profile overlay (handheld `settings.json` never mutated on disk; crash/unplug restores handheld).
//! - Hard negative guard: Android built-in dual-screen handhelds (Retroid Pocket Duo, AYN Thor, RG DS Plus) and
//!   clamped add-ons (`Place::Above`) NEVER trigger Dock Mode.
//! - Automatic Bluetooth / USB Player 1 controller promotion + Zero-Lockout fallback to built-in controls across
//!   `pocket-core` (`players`), `pad_bridge`, and `android_pads`.
//! - PipeWire HDMI audio routing + wired headphone / Bluetooth audio priority + H700 `QUIET_TV` preservation.
//! - Platform visibility & parity (`docs/PLATFORMS.md`, Android TV hide, no-HDMI device hiding).

use std::time::{Duration, Instant};

use pocket_ui::android_pads::{Device as AndroidPad, Pads as AndroidPads};
use pocket_ui::audio_route::{plan_hdmi_route, HdmiRouteAction};
use pocket_ui::display_out::{self, Tv};
use pocket_ui::dock_mode::{DisplaySource, DockAudio, DockSession, HandheldSnapshot, TvDisplay};
use pocket_ui::pad::{bridge::{BridgeSeats, EffectiveOrderWatch}, Controller, PadEvent, BUILTIN};
use pocket_ui::players::{self, EffectiveOrder, Inputs, Mode, Order, Seats};
use pocket_ui::second_display::{self, Device as AndroidDevice, Kind, Panel, Place, FLAG_PRESENTATION, STATE_OFF};
use pocket_ui::settings::{Frames, Settings, TextSize, Theme};

fn linux_tv(w: u32, h: u32, sound: bool) -> Tv {
    Tv { name: "DP-1".into(), w, h, mhz: 60_000, sound }
}

fn bt_pad(key: &str, name: &str) -> Controller {
    Controller { key: key.into(), name: name.into(), gamepad: true, node: format!("/dev/input/{key}") }
}

fn panel(id: i32, name: &str, w: u32, h: u32, kind: Kind, dpi: Option<(u32, u32, u32)>) -> Panel {
    Panel { id, name: name.into(), w, h, flags: FLAG_PRESENTATION, kind, state: 2, dpi }
}

#[test]
fn non_destructive_tv_overlay_preserves_handheld_settings_on_disk_across_dock_edits_and_crash() {
    let dir = tempfile::tempdir().unwrap();
    let handheld = Settings {
        theme: Theme::Shelf,
        text_size: TextSize::Normal,
        frames: Frames::Off,
        onboarded: true,
        ..Default::default()
    };
    handheld.save(dir.path());

    let mut cfg = handheld.dock.clone();
    let mut session = DockSession::new();
    let base = HandheldSnapshot { theme: handheld.theme, text_size: handheld.text_size, frames: handheld.frames };

    // Plug into a 1080p TV: overlay switches runtime UI to 16:9 Cabinet + Large couch text.
    let tv_disp = TvDisplay::from_linux(&linux_tv(1920, 1080, true), DisplaySource::Sway);
    let tr_in = session.update(Some(tv_disp), &cfg, base);
    assert!(tr_in.entered_dock());
    assert_eq!(tr_in.effective.theme, Theme::Cabinet);
    assert_eq!(tr_in.effective.text_size, TextSize::Large);
    assert!(tr_in.effective.couch_mode);

    // Edit Layout, Text size, and Frames while docked: must write to `cfg`, NEVER to handheld fields on disk!
    assert!(session.edit_theme(&mut cfg, Theme::Big));
    assert!(session.edit_text_size(&mut cfg, TextSize::Large));
    assert!(session.edit_frames(&mut cfg, Frames::Every));
    cfg.safe_margin_percent = 3;

    let runtime_now = HandheldSnapshot { theme: Theme::Big, text_size: TextSize::Large, frames: Frames::Every };
    let saved_hh = session.handheld_to_save(runtime_now);
    assert_eq!(saved_hh, base, "handheld snapshot must stay untouched while docked");

    // Persist settings while docked (as App::save_settings does).
    Settings {
        theme: saved_hh.theme,
        text_size: saved_hh.text_size,
        frames: saved_hh.frames,
        dock: cfg.clone(),
        onboarded: true,
        ..Default::default()
    }
    .save(dir.path());

    // Simulate power-loss crash and reboot unplugged: reload from disk -> exact original handheld profile!
    let after_crash = Settings::load(dir.path());
    assert_eq!(after_crash.theme, Theme::Shelf);
    assert_eq!(after_crash.text_size, TextSize::Normal);
    assert_eq!(after_crash.frames, Frames::Off);
    assert_eq!(after_crash.dock.tv_theme, Some(Theme::Big));
    assert_eq!(after_crash.dock.tv_frames, Some(Frames::Every));
    assert_eq!(after_crash.dock.safe_margin_percent, 3);

    // Live unplug rolls back runtime state atomically to handheld values.
    let tr_out = session.update(None, &cfg, runtime_now);
    assert!(tr_out.left_dock());
    assert!(!tr_out.effective.docked_active);
    assert_eq!(tr_out.effective.theme, Theme::Shelf);
    assert_eq!(tr_out.effective.text_size, TextSize::Normal);
    assert_eq!(tr_out.effective.frames, Frames::Off);
    assert!(!tr_out.effective.couch_mode);
    assert_eq!(tr_out.effective.safe_margin_percent, 0);
}

#[test]
fn hard_negative_guard_built_in_dual_screens_and_addons_never_trigger_dock_mode() {
    // Retroid Pocket Duo (built-in dual screen) MUST NEVER trigger Dock Mode.
    let duo_dev = AndroidDevice { manufacturer: "Retroid".into(), model: "Retroid Pocket Duo".into(), force: String::new() };
    let duo_panels = vec![
        panel(0, "Built-in Screen", 1920, 1080, Kind::Internal, Some((4000, 4000, 400))),
        panel(2, "Built-in Screen", 1280, 960, Kind::Internal, Some((3556, 3556, 360))),
    ];
    let duo_pair = second_display::pick(&duo_panels, &duo_dev).expect("Duo dual pair");
    assert!(duo_pair.built_in);
    assert_eq!(
        TvDisplay::from_android_pair(&duo_pair, false),
        None,
        "Retroid Pocket Duo built-in second screen MUST NEVER trigger Dock Mode"
    );

    // Anbernic RG DS Plus (built-in dual 1024x768) MUST NEVER trigger Dock Mode.
    let rgds_dev = AndroidDevice { manufacturer: "Anbernic".into(), model: "RG DS Plus".into(), force: String::new() };
    let rgds_panels = vec![
        panel(0, "Built-in Screen", 1024, 768, Kind::Internal, None),
        panel(1, "Built-in Screen", 1024, 768, Kind::Internal, None),
    ];
    let rgds_pair = second_display::pick(&rgds_panels, &rgds_dev).expect("RG DS Plus pair");
    assert!(rgds_pair.built_in);
    assert_eq!(TvDisplay::from_android_pair(&rgds_pair, false), None);

    // Retroid Dual Screen Add-on (USB-C clamped 5.5" 1080p -> Place::Above) MUST NEVER trigger Dock Mode.
    let rp5_dev = AndroidDevice { manufacturer: "Retroid".into(), model: "Retroid Pocket 5".into(), force: String::new() };
    let addon_panels = vec![
        panel(0, "Built-in Screen", 1920, 1080, Kind::Internal, Some((4000, 4000, 400))),
        panel(3, "HDMI Screen", 1920, 1080, Kind::External, Some((4000, 4000, 400))),
    ];
    let addon_pair = second_display::pick(&addon_panels, &rp5_dev).expect("Retroid add-on pair");
    assert!(!addon_pair.built_in && addon_pair.place == Place::Above);
    assert_eq!(TvDisplay::from_android_pair(&addon_pair, false), None);

    // Real external HDMI TV (!built_in && Place::Beside) DOES trigger Dock Mode!
    let tv_panels = vec![
        panel(0, "Built-in Screen", 1920, 1080, Kind::Internal, Some((4000, 4000, 400))),
        panel(4, "HDMI Screen", 1920, 1080, Kind::External, Some((400, 400, 160))),
    ];
    let tv_pair = second_display::pick(&tv_panels, &rp5_dev).expect("External TV pair");
    assert!(!tv_pair.built_in && tv_pair.place == Place::Beside);
    let tv = TvDisplay::from_android_pair(&tv_pair, false).expect("External HDMI TV triggers Dock Mode");
    assert_eq!((tv.w, tv.h, tv.source), (1920, 1080, DisplaySource::Android));

    // Retroid Pocket Duo plugged into an external HDMI TV (with built-in lower panel off) DOES trigger Dock Mode.
    let duo_tv_panels = vec![
        panel(0, "Built-in Screen", 1920, 1080, Kind::Internal, Some((4000, 4000, 400))),
        Panel { id: 2, name: "Built-in Screen".into(), w: 1280, h: 960, flags: FLAG_PRESENTATION, kind: Kind::Internal, state: STATE_OFF, dpi: None },
        panel(5, "HDMI Screen", 1920, 1080, Kind::External, Some((400, 400, 160))),
    ];
    let duo_tv_pair = second_display::pick(&duo_tv_panels, &duo_dev).expect("Duo on HDMI TV");
    assert!(!duo_tv_pair.built_in && duo_tv_pair.place == Place::Beside);
    assert!(TvDisplay::from_android_pair(&duo_tv_pair, false).is_some());
}

#[test]
fn external_p1_promotion_and_zero_lockout_hold_across_pocket_core_pad_bridge_and_android_pads() {
    let dir = tempfile::tempdir().unwrap();
    let eff_path = dir.path().join("effective-players.json");
    let base = vec![BUILTIN.to_string()];
    Order { order: base.clone() }.save(dir.path()).unwrap();

    let builtin = Controller::builtin();
    let ds = bt_pad("bt:ds", "DualSense Wireless Controller");
    let xbox = bt_pad("bt:xb", "Xbox Wireless Controller");

    // 1. Pure effective_order + pocket-core Inputs: Zero-Lockout when 0 externals, live promotion + recovery.
    let eff_zero = players::effective_order(&base, &[builtin.clone()], true);
    assert_eq!(Seats::arrange(&eff_zero, &[builtin.clone()], Mode::Compact).keys(), ["builtin", "", "", ""]);

    let inputs = Inputs::new_with_dock(base.clone(), true, None);
    inputs.feed(PadEvent::Connected { source: 1, controller: builtin.clone() }, |_| {});
    inputs.arrange();
    assert_eq!(inputs.seats().keys(), ["builtin", "", "", ""], "Zero-Lockout at start");

    inputs.feed(PadEvent::Connected { source: 2, controller: ds.clone() }, |_| {});
    assert_eq!(inputs.seats().keys(), ["bt:ds", "builtin", "", ""], "BT pad promoted to P1");
    inputs.feed(PadEvent::Connected { source: 3, controller: xbox.clone() }, |_| {});
    assert_eq!(inputs.seats().keys(), ["bt:ds", "bt:xb", "builtin", ""]);
    inputs.feed(PadEvent::Disconnected { source: 2 }, |_| {});
    inputs.feed(PadEvent::Disconnected { source: 3 }, |_| {});
    assert_eq!(inputs.seats().keys(), ["builtin", "", "", ""], "Zero-Lockout fallback on disconnect");

    // 2. Standalone pad_bridge: live EffectiveOrderWatch + seat-change neutral flush mask.
    let mut watch = EffectiveOrderWatch::at(eff_path.clone(), dir.path());
    let mut bridge = BridgeSeats::new(watch.current().clone(), &[builtin.clone(), ds.clone()]);
    assert_eq!(bridge.seats.keys(), ["builtin", "bt:ds", "", ""]);
    EffectiveOrder { order: base.clone(), dock_prefer_external: true, exact: false }
        .write_at(&eff_path)
        .unwrap();
    let next = watch.poll(Instant::now() + Duration::from_secs(1)).expect("bridge sees dock order");
    assert_eq!(bridge.apply_order(next, &[builtin.clone(), ds.clone()]), 0b11);
    assert_eq!(bridge.seats.keys(), ["bt:ds", "builtin", "", ""]);
    assert_eq!(bridge.on_roster(&[builtin.clone()]), 0b11);
    assert_eq!(bridge.seats.keys(), ["builtin", "", "", ""]);
    assert_eq!(Order::load(dir.path()).order, base, "players.json on disk stayed untouched");

    // 3. Android Pads: 7-column roster with isExternal + Zero-Lockout fallback.
    let mut apads = AndroidPads::default();
    apads.set_multiplayer(true);
    apads.set_dock_external_p1(true);
    let own = AndroidPad::parse("4\trg\tretrogame_joypad\t1\t1\t0\t0").unwrap();
    let bt = AndroidPad::parse("12\tds\tDualSense Wireless Controller\t1356\t3302\t1\t1").unwrap();
    apads.roster(vec![own.clone()]);
    assert_eq!(apads.player_of(4), Some(0), "Android Zero-Lockout");
    apads.roster(vec![own.clone(), bt.clone()]);
    assert_eq!((apads.player_of(12), apads.player_of(4)), (Some(0), Some(1)));
    apads.roster(vec![own.clone()]);
    assert_eq!(apads.player_of(4), Some(0), "Android Zero-Lockout recovery");
}

#[test]
fn pipewire_hdmi_audio_routing_preserves_headphone_bt_priority_and_h700_quiet_tv() {
    let spk = "alsa_output._sys_devices_platform_sound.HiFi__Speaker__sink";
    let bt = "bluez_output.AC_80_0A_12_34_56.1";
    let hp = "alsa_output._sys_devices_platform_sound.HiFi__Headphones__sink";
    let sinks = format!(r#"[{{"name":"{spk}","ports":[]}}]"#);
    let cards = r#"[{"name":"alsa_card.platform-sound","active_profile":"HiFi","profiles":{"HiFi":{"available":true,"priority":8000},"HDMI":{"available":true,"priority":6000}}}]"#;

    // Normal HDMI TV without headphones/BT -> switches to HDMI profile.
    assert_eq!(
        plan_hdmi_route(true, DockAudio::Auto.is_auto(), spk, &sinks, cards, Some(false)),
        HdmiRouteAction::SetCardProfile { card: "alsa_card.platform-sound".into(), profile: "HDMI".into() }
    );
    // Wired headphones ALWAYS win over HDMI.
    assert_eq!(plan_hdmi_route(true, true, hp, &sinks, cards, Some(true)), HdmiRouteAction::KeptOnDevice);
    // Bluetooth headphones ALWAYS win over HDMI.
    assert_eq!(plan_hdmi_route(true, true, bt, &sinks, cards, Some(false)), HdmiRouteAction::KeptOnDevice);
    // H700 without HDMI audio (`tv_sound == false`) NEVER switches PipeWire and keeps QUIET_TV message!
    assert_eq!(plan_hdmi_route(false, true, spk, &sinks, cards, Some(false)), HdmiRouteAction::KeptOnDevice);
    let h700_tv = linux_tv(1280, 720, false);
    assert_eq!(display_out::change_message(None, Some(&h700_tv)), Some(display_out::QUIET_TV));
}

#[test]
fn dock_mode_platform_parity_and_android_tv_hiding() {
    // Documented in docs/PLATFORMS.md.
    let platforms = include_str!("../docs/PLATFORMS.md");
    assert!(platforms.contains("`dock_mode`"), "docs/PLATFORMS.md must document `dock_mode`");
    // Shown on both Linux handhelds and Android handhelds (not in ANDROID_HIDES).
    assert!(!pocket_ui::device::ANDROID_HIDES.contains(&"dock_mode"));
    assert!(!pocket_ui::device::hides_with("dock_mode", true, false, true, false), "shown on Android handhelds");
    // Hidden on Android TV (already a TV).
    assert!(pocket_ui::tv_mode::TV_HIDES.contains(&"dock_mode"));
    {
        let _tv = pocket_ui::tv_mode::for_this_thread(true);
        assert!(pocket_ui::device::hides("dock_mode", false, false), "hidden on Android TV");
    }
    // Single-screen no-HDMI handhelds report offers_dock_mode() == false.
    assert!(!pocket_ui::device::from_override("rp-classic").offers_dock_mode(), "Retroid Pocket Classic has no video-out");
    assert!(!pocket_ui::device::from_override("rgdsplus").offers_dock_mode(), "RG DS Plus has no HDMI out");
    assert!(!pocket_ui::device::from_override("r36s").offers_dock_mode(), "RK3326 R36S has no HDMI out");
    assert!(pocket_ui::device::from_override("miniv2").offers_dock_mode(), "Retroid Pocket Mini V2 has USB-C DisplayPort");
    assert!(pocket_ui::device::from_override("rg35xx-plus").offers_dock_mode(), "Anbernic RG35XX Plus has mini-HDMI");
}
