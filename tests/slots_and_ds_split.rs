//! End-to-end behavior, layout, and pixel guard tests for unambiguous Android/dual-screen save slots
//! and honest dual-screen split screen-swap controls (NDS, 3DS, GBA DS vs regular GBA).

use pocket_ui::{
    controls::{self, ControlsPage, Mapping},
    controls_card,
    ds_dual::{self, DualProfile, SplitButtons, BUTTON_L3, BUTTON_R3},
    ds_pad::{self, Pad, LAYOUT},
    font_style::{self, FontStyle, RetroLetters},
    gfx::Canvas,
    i18n::{self, Lang},
    image::Image,
    lower_deck::{ConfirmAction, ConfirmChoice, SlotConfirm, SlotPolicy, SlotTapOutcome},
    palette::pal,
    pause_list::{self, Cursors, Item, StepEffect, StepKind},
    pause_page::{self, MainPage, MainRow, RowKind, Window},
    retro,
    scaled_layout,
    text::{Face, Text},
    touch::HitMap,
    type_scale::{self, TextSize},
};
use std::time::{Duration, Instant};

#[test]
fn filled_slot_requires_confirmation_and_rejects_stale_or_locked_states() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("Game");
    let state0 = pocket_ui::slots::state_path(&base, 0);
    let pic0 = pocket_ui::slots::preview_path(&state0);
    std::fs::write(&state0, b"slot0-state").unwrap();
    std::fs::write(&pic0, b"png-v1").unwrap();

    let normal = SlotPolicy { states_allowed: true, hardcore: false, kids: false, recovery: false };
    let shown = pocket_ui::lower_deck::slot_fingerprint(&base);

    // Empty slot saves directly; filled slot opens confirmation defaulting to Cancel (never 1-tap Load).
    assert_eq!(SlotConfirm::open(&base, shown, 1, normal), SlotTapOutcome::SaveEmpty(1));
    let SlotTapOutcome::ConfirmFilled(mut confirm) = SlotConfirm::open(&base, shown, 0, normal) else {
        panic!("filled slot must open confirmation instead of loading immediately");
    };
    assert_eq!(confirm.choice, ConfirmChoice::Cancel);
    assert_eq!(confirm.title(), "Load slot 1?");
    assert_eq!(confirm.confirm(&base, normal), ConfirmAction::Cancelled);

    confirm.step(1);
    assert_eq!(confirm.choice, ConfirmChoice::Load);
    assert!(confirm.note(1_800_000_120).contains("Replaces your current progress."));
    assert_eq!(confirm.confirm(&base, normal), ConfirmAction::Load(0));

    confirm.step(1);
    assert_eq!(confirm.choice, ConfirmChoice::Overwrite);
    assert!(confirm.note(1_800_000_120).contains("replaces the save"));
    assert_eq!(confirm.confirm(&base, normal), ConfirmAction::Overwrite(0));

    // Preview changing on disk invalidates any pending Load or Overwrite.
    std::fs::write(&pic0, b"png-v2-changed-size").unwrap();
    assert_eq!(confirm.confirm(&base, normal), ConfirmAction::Stale);
    confirm.choice = ConfirmChoice::Load;
    assert_eq!(confirm.confirm(&base, normal), ConfirmAction::Stale);
    assert_eq!(SlotConfirm::open(&base, shown, 0, normal), SlotTapOutcome::Ignored);
    assert_eq!(SlotConfirm::open(&base, shown, 1, normal), SlotTapOutcome::Ignored);

    // Locked modes (Hardcore, Kids Mode, Recovery, states disabled) block every slot action and open confirmation.
    let fresh = pocket_ui::lower_deck::slot_fingerprint(&base);
    let SlotTapOutcome::ConfirmFilled(mut armed) = SlotConfirm::open(&base, fresh, 0, normal) else {
        panic!("fresh snapshot opens confirmation");
    };
    armed.choice = ConfirmChoice::Load;
    for locked in [
        SlotPolicy { hardcore: true, ..normal },
        SlotPolicy { kids: true, ..normal },
        SlotPolicy { recovery: true, ..normal },
        SlotPolicy { states_allowed: false, ..normal },
    ] {
        assert_eq!(SlotConfirm::open(&base, fresh, 0, locked), SlotTapOutcome::Ignored);
        assert_eq!(SlotConfirm::open(&base, fresh, 1, locked), SlotTapOutcome::Ignored);
        assert_eq!(SlotConfirm::open_direct(&base, 0, locked), None);
        assert_eq!(armed.confirm(&base, locked), ConfirmAction::Stale);
    }
}

#[test]
fn l1_r1_never_switch_slots_on_continue_or_locked_modes() {
    let initial = Cursors { save: 1, load: 2, start: false };
    for item in [
        Some(Item::Continue),
        Some(Item::Earlier),
        Some(Item::Disc),
        Some(Item::SwapScreens),
        Some(Item::Options),
        Some(Item::Achievements),
        Some(Item::Quit),
        None,
    ] {
        for back in [false, true] {
            let mut cur = initial;
            assert_eq!(
                pause_list::step_row(&mut cur, item, StepKind::Shoulder, back, 4, 4, true, true),
                StepEffect::None,
                "L1/R1 must not step slots on {item:?}"
            );
            assert_eq!(cur, initial);
        }
    }
    let mut cur = initial;
    assert_eq!(pause_list::step_row(&mut cur, Some(Item::Save), StepKind::Shoulder, false, 4, 4, true, true), StepEffect::Slot);
    assert_eq!(cur.save, 2);
    let mut locked = initial;
    assert_eq!(pause_list::step_row(&mut locked, Some(Item::Save), StepKind::Shoulder, false, 4, 4, false, true), StepEffect::None);
    assert_eq!(locked, initial);

    assert!(!pause_list::sheet_shoulder_allowed(0, 100, true), "Continue ignores L1/R1");
    assert!(pause_list::sheet_shoulder_allowed(100, 100, true), "Slot picker allows L1/R1");
    assert!(!pause_list::sheet_shoulder_allowed(100, 100, false), "Locked mode blocks sheet shoulders");
    assert!(pause_list::touch_selects_first(Item::Load) && pause_list::touch_selects_first(Item::Save));
    assert!(!pause_list::touch_selects_first(Item::Continue) && !pause_list::touch_selects_first(Item::SwapScreens));
}

#[test]
fn ds_3ds_gba_ds_split_swap_is_present_and_honest_without_false_hold_or_r3() {
    // Pause menu order: Swap screens right before Options only when split is active.
    let split_order = pause_list::order_for(true, true, false, false, true);
    let plain_order = pause_list::order_for(true, true, false, false, false);
    assert!(!plain_order.contains(&Item::SwapScreens));
    let swap_i = split_order.iter().position(|&i| i == Item::SwapScreens).expect("Swap screens in split order");
    let opt_i = split_order.iter().position(|&i| i == Item::Options).unwrap();
    assert_eq!(swap_i + 1, opt_i);
    assert!(pause_page::shows_game(RowKind::Swap, false, true));

    // Availability separates NDS, 3DS, GBA DS (stacked 3:4 vs 240x160), and regular GBA.
    assert!(ds_dual::split_swap_available("nds", "dsperate", true, Some((256, 384))));
    assert!(ds_dual::split_swap_available("3ds", "azahar", true, Some((400, 480))));
    assert!(ds_dual::split_swap_available("gba", "gba_ds", true, Some((480, 640))));
    assert!(!ds_dual::split_swap_available("gba", "gba_ds", true, Some((240, 160))));
    assert!(!ds_dual::split_swap_available("gba", "mgba", true, Some((480, 640))));
    assert!(!ds_dual::split_swap_available("gba", "armgba", true, Some((480, 640))));

    // NDS split pad input: fresh press swaps once, holding never sends R3.
    let nds_mapped = Mapping::defaults_on("nds", false);
    let nds_unmapped = Mapping::defaults_on("nds", true);
    let r2 = 1 << 13;
    let mut pad = Pad::default();
    let t0 = Instant::now();
    let f0 = pad.apply_at_in("nds", &nds_mapped, r2, [0; 4], t0, true);
    assert_eq!((f0.buttons, f0.swap), (0, true));
    let f_hold = pad.apply_at_in("nds", &nds_mapped, r2, [0; 4], t0 + Duration::from_millis(800), true);
    assert_eq!((f_hold.buttons, f_hold.swap), (0, false), "holding in split never emits R3");
    let f_rel = pad.apply_at_in("nds", &nds_mapped, 0, [0; 4], t0 + Duration::from_millis(900), true);
    assert_eq!((f_rel.buttons, f_rel.swap), (0, false));

    // 3DS split input: L3 swaps exactly once per press and never leaks to Azahar.
    let mut sb = SplitButtons::default();
    assert_eq!(sb.apply(DualProfile::N3ds, true, BUTTON_L3 | (1 << 8)), (1 << 8, true));
    assert_eq!(sb.apply(DualProfile::N3ds, true, BUTTON_L3 | (1 << 8)), (1 << 8, false));
    assert_eq!(sb.apply(DualProfile::N3ds, true, 0), (0, false));
    assert_eq!(sb.apply(DualProfile::N3ds, true, BUTTON_L3), (0, true));
    assert_eq!(sb.apply(DualProfile::Nds, true, BUTTON_R3 | (1 << 8)), (1 << 8, false));

    // Controls page and Controls card in split: honest help, zero hold-to-cycle or R3 promises.
    let n3ds = Mapping::defaults("3ds");
    let gba = Mapping::defaults("gba");
    for (sys, mapping) in [("nds", &nds_mapped), ("nds", &nds_unmapped), ("3ds", &n3ds), ("gba", &gba)] {
        let page = ControlsPage { system: sys.into(), mapping: *mapping, targets: Vec::new(), browse: None };
        let rows = page.rows_in(true);
        assert!(rows[0].2.contains("Swap screens"), "{sys}: {}", rows[0].2);
        for (_, _, desc) in &rows {
            assert!(!desc.to_lowercase().contains("hold to show") && !desc.contains("next layout") && !desc.contains("next Nintendo DS layout"), "{sys}: {desc}");
        }
        let card = controls_card::build_for(
            &controls_card::Input {
                system: sys,
                system_name: sys,
                game: "Test",
                mapping,
                core_names: &[],
                shortcuts: None,
                extra_shortcuts: &[], notices: &[],
                layout: None,
                menu_key: "Back",
                touch: false,
            },
            true,
            true,
        );
        let note = card.note.as_deref().expect("split card has honest note");
        assert!(note.contains("Swap screens") && !note.to_lowercase().contains("hold") && !note.contains("R3") && !note.contains("next layout"), "{sys}: {note}");
        if sys == "nds" {
            assert_eq!(card.slots[15].label, None, "R3 hidden on NDS split card");
            if mapping.target[13] == Some(LAYOUT) {
                assert_eq!(card.slots[13].label.as_deref(), Some("Swap screens"));
            }
        }
        if sys == "3ds" {
            assert_eq!(card.slots[14].label.as_deref(), Some("Swap screens"));
        }
    }
    // Regular GBA (split=false) never mentions Swap screens.
    let gba_page = ControlsPage { system: "gba".into(), mapping: gba, targets: Vec::new(), browse: None };
    assert!(gba_page.rows_in(false).iter().all(|(_, _, d)| !d.contains("Swap screens")));
    let _ = ds_pad::layout_help_for(&nds_mapped, controls::physical_label, true);
}

#[test]
fn pause_swap_and_slot_confirm_fit_sharp_across_resolutions_styles_and_all_languages() {
    let screens: [((u32, u32), (u32, u32)); 4] = [
        ((1280, 960), (640, 480)),
        ((1440, 1440), (720, 720)),
        ((1280, 720), (1280, 720)),
        ((1920, 1080), (1920, 1080)),
    ];
    let looks = [
        (FontStyle::Barlow, RetroLetters::Pixelify),
        (FontStyle::Retro, RetroLetters::Pixelify),
        (FontStyle::Retro, RetroLetters::Departure),
    ];
    let sample = Image {
        w: 256,
        h: 192,
        px: (0..256 * 192).map(|i| if (i / 256 + i % 256) % 2 == 0 { 0xff2a8844 } else { 0xff1e6299 }).collect(),
    };
    let swap_rows: Vec<MainRow> = [
        ("Continue", retro::Icon::Continue, None, false),
        ("Save", retro::Icon::Save, Some("1"), true),
        ("Load", retro::Icon::Load, Some("2"), true),
        ("Swap screens", retro::Icon::Look, None, false),
        ("Options", retro::Icon::Options, None, true),
        ("Save & quit", retro::Icon::Quit, None, false),
    ]
    .into_iter()
    .map(|(label, icon, chip, arrows)| MainRow {
        label: label.into(),
        icon,
        enabled: true,
        opens: label == "Options",
        chip: chip.map(Into::into),
        widest: chip.map(Into::into),
        arrows: arrows && chip.is_some(),
    })
    .collect();
    let confirm_rows: Vec<MainRow> = [
        ("Cancel", retro::Icon::Continue),
        ("Load", retro::Icon::Load),
        ("Overwrite", retro::Icon::Save),
    ]
    .into_iter()
    .map(|(label, icon)| MainRow { label: label.into(), icon, enabled: true, opens: false, chip: None, widest: None, arrows: false })
    .collect();
    let swap_hints = pause_page::main_hints(None, false, false, false);
    let confirm_hints: [(&str, &str); 2] = [("B", "Cancel"), ("A", "OK")];
    let strip_h = |_: i32| 28;
    let mut text = Text::builtin_with_cjk().following_font();
    let mut faults = Vec::new();
    let was_size = type_scale::get();

    for (style, letters) in looks {
        let _style = font_style::for_this_thread(style, letters);
        let retro = style == FontStyle::Retro;
        for size in [TextSize::Normal, TextSize::Large] {
            type_scale::set(size);
            for ((cw, ch), (pw, ph)) in screens {
                scaled_layout::set_step((cw, ch), (pw, ph));
                let _panel = type_scale::panel(type_scale::wide_page(cw as i32, ch as i32));
                let square = pause_page::square_main(cw as i32, ch as i32);
                for lang in Lang::ALL {
                    let _lang = i18n::for_this_thread(lang);
                    let at = format!("{pw}x{ph} {style:?}/{letters:?} {size:?} {lang:?}");
                    let confirm_title = i18n::tr("Load slot 2?");
                    let cases: [(&str, &str, &[MainRow], usize, &str, &[(&str, &str)]); 2] = [
                        ("swap", "Chrono Trigger", &swap_rows, 3, "Swap top and bottom displays. Also tap R2 in play.", &swap_hints),
                        ("confirm", &confirm_title, &confirm_rows, 1, "Saved 2 min ago. Replaces your current progress.", &confirm_hints),
                    ];
                    for (tag, title, rows, sel, note, hints) in cases {
                        let mut px = vec![0u32; (cw * ch) as usize];
                        let mut c = Canvas::new(&mut px, cw, ch);
                        c.clear(pal().void);
                        let page = MainPage {
                            title,
                            battery: None,
                            trouble: None,
                            rows,
                            sel,
                            window: Some(Window { picture: Some(&sample), empty: "No picture", note: note.into(), slots: false, strip_h: &strip_h, crop: None }),
                            quitting: None,
                            note: None,
                            hints,
                            shape: Some((4, 3)),
                        };
                        let out = pause_page::paint_main(&mut c, &mut text, &page);
                        pause_page::finish_main(&mut c, &mut text, &mut HitMap::default(), &page, &out);

                        let Some((wx, wy, ww, wh)) = out.window else {
                            faults.push(format!("{at} {tag}: missing preview window"));
                            continue;
                        };
                        let px_ref = &px;
                        let lit = (wy + 4..wy + wh - 4)
                            .step_by(8)
                            .flat_map(|y| (wx + 4..wx + ww - 4).step_by(8).map(move |x| px_ref[(y as u32 * cw + x as u32) as usize]))
                            .filter(|&p| p != 0 && p != pal().void)
                            .count();
                        if lit == 0 {
                            faults.push(format!("{at} {tag}: empty preview window"));
                        }
                        if !retro && !square {
                            let win_left = wx - 12;
                            let gap_x = (win_left - 6).max(0) as u32;
                            let row_a = out.rows[sel];
                            let leaked = (row_a.y..row_a.y + row_a.h)
                                .filter(|&y| px[(y as u32 * cw + gap_x) as usize] != pal().void)
                                .count();
                            if leaked > 0 {
                                faults.push(format!("{at} {tag}: selected row {:?} spilled into preview gap ({leaked} px)", rows[sel].label));
                            }
                        }
                        let row_a = out.rows[sel];
                        let icon_k = (2 * row_a.h.min(80) / 80).max(1);
                        let text_x = if retro { pocket_ui::kit::PAD + 10 * retro::U + retro::ICON * icon_k + 4 * retro::U } else { pocket_ui::kit::PAD + pocket_ui::kit::BTN_PAD };
                        let frame_r = if retro { 16 } else { 12 };
                        let label_room = if retro {
                            // Retro's rows' window width (`retro_list_w`)
                            let max_w = cw as i32 - pocket_ui::kit::PAD - (cw as i32 / 3 + 32) - pause_page::RETRO_GAP - pocket_ui::kit::PAD;
                            pocket_ui::kit::PAD + max_w - pause_page::RETRO_ROW_END - text_x
                        } else if square {
                            cw as i32 - 2 * pocket_ui::kit::PAD - 40 - (cw as i32 * 40 / 100 + 2 * frame_r) - 2 * pocket_ui::kit::BTN_PAD
                        } else {
                            cw as i32 - pocket_ui::kit::PAD - cw as i32 / 2 - 2 * frame_r - 16 - (pocket_ui::kit::PAD + 2 * pocket_ui::kit::BTN_PAD)
                        };
                        let (_, fitted) = text.fit_sizes(
                            Face::Body,
                            &[pocket_ui::kit::FONT, pocket_ui::kit::FONT * 5 / 6, pocket_ui::kit::FONT * 2 / 3, pocket_ui::kit::SMALL, pocket_ui::kit::SMALL * 5 / 6],
                            &rows[sel].label,
                            label_room.max(0),
                        );
                        if fitted.contains('…') {
                            faults.push(format!("{at} {tag}: label {:?} truncated to {fitted:?}", rows[sel].label));
                        }
                    }
                }
            }
        }
    }
    scaled_layout::set_step((1280, 720), (1280, 720));
    type_scale::set(was_size);
    assert!(faults.is_empty(), "{} layout faults:\n{}", faults.len(), faults.join("\n"));
}
