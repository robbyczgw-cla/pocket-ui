//! Renders real pocket-ui comparison boards for Living Cases (playtime patina 0h/20h/60h/sealed
//! and 3-frame tilt glint sequence) using the actual `media`, `case_patina`, `shrink_wrap`, and
//! `cabinet_art::draw_turning_glint` painters.
//!
//! Usage: `cargo run --example living_shelf_preview -- <out_dir>`

use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;

use pocket_ui::cabinet_art::{self as art, Look, Turn};
use pocket_ui::case_patina::{self, PatinaTier};
use pocket_ui::gfx::Canvas;
use pocket_ui::media::{self, Medium};
use pocket_ui::shrink_wrap;
use pocket_ui::text::{Face, Text};

fn save_png(path: &std::path::Path, w: u32, h: u32, px: &[u32]) {
    let file = File::create(path).expect("create png");
    let mut enc = png::Encoder::new(BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().expect("png header");
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for &p in px {
        rgb.push(((p >> 16) & 0xff) as u8);
        rgb.push(((p >> 8) & 0xff) as u8);
        rgb.push((p & 0xff) as u8);
    }
    writer.write_image_data(&rgb).expect("png data");
}

fn draw_panel(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, bg: u32, border: u32) {
    c.rect(x, y, w, h, border);
    c.rect(x + 2, y + 2, w - 4, h - 4, bg);
}

fn render_patina_board(text: &mut Text, out: &std::path::Path) {
    let (w, h) = (1280usize, 720usize);
    let mut buf = vec![0x140E0Cu32; w * h];
    let mut c = Canvas::new(&mut buf, w as u32, h as u32);

    text.draw(&mut c, Face::Title, 28, 40, 52, 0xF3E5C7, "LIVING CASES: PLAYTIME PATINA (BAKED ONCE IN PIC CACHE)");
    text.draw(&mut c, Face::Body, 18, 40, 82, 0xB8A692, "SNES & GBA cardboard boxes: 0 h fresh, 80 h sealed (0 patina), 20 h Loved, 60 h Classic");

    let cols = [
        ("0 h  FRESH", 0u64, false, 0xA89886),
        ("80 h  SEALED (0 PATINA)", 80 * 3600, true, 0x90B8D0),
        ("20 h  LOVED (15 h+)", 20 * 3600, false, 0xF08A3E),
        ("60 h  CLASSIC (50 h+)", 60 * 3600, false, 0xE0AD4E),
    ];

    let snes_look = Look { color: 0x3A2C56, band: 0x261C3B, plastic: 0x222028, tape: false };
    let gba_look = Look { color: 0x214C3A, band: 0x163427, plastic: 0x222028, tape: false };

    let card_w = 286;
    let gap = 18;
    let start_x = 40;

    for (i, &(label, secs, sealed, accent)) in cols.iter().enumerate() {
        let cx = start_x + i as i32 * (card_w + gap);
        draw_panel(&mut c, cx, 108, card_w, 576, 0x1C1512, 0x3D3029);
        c.rect(cx + 2, 110, card_w - 4, 4, accent);
        text.draw(&mut c, Face::Title, 17, cx + 16, 142, accent, label);

        // SNES front + spine (k = 0.72 fits cleanly inside the 286 px card with room for its spine beside it)
        let tier_snes = PatinaTier::of(Medium::Snes, secs, sealed);
        let k_snes = 0.72;
        let mut s_front = media::front(text, Medium::Snes, k_snes, snes_look, "Chrono Trigger", None, None, "SNES");
        let mut s_spine = media::spine(text, Medium::Snes, k_snes, snes_look, "Chrono Trigger");
        case_patina::apply_front(&mut s_front, tier_snes, 0xC0FFEE);
        case_patina::apply_spine(&mut s_spine, tier_snes, 0xC0FFEE);
        if sealed {
            shrink_wrap::wrap(&mut s_front, media::shelf_scale() * k_snes, 0xC0FFEE, shrink_wrap::Glare::Front);
            shrink_wrap::wrap(&mut s_spine, media::shelf_scale() * k_snes, 0xC0FFEE, shrink_wrap::Glare::Spine);
        }
        let sfx = cx + (card_w - (s_front.w + 14 + s_spine.w)) / 2;
        let sfy = 172;
        art::soft_shadow(&mut c, sfx + 6, sfy + 8, s_front.w, s_front.h, 12, 0.45, (0, h as i32));
        art::blit(&mut c, &s_front, sfx, sfy, 256, (0, h as i32));
        art::blit(&mut c, &s_spine, sfx + s_front.w + 14, sfy + (s_front.h - s_spine.h) / 2, 256, (0, h as i32));
        text.draw(&mut c, Face::Body, 15, cx + 16, sfy + s_front.h + 26, 0xB8A692, "SNES front + spine");

        // GBA front + spine
        let tier_gba = PatinaTier::of(Medium::Gba, secs, sealed);
        let k_gba = 0.88;
        let mut g_front = media::front(text, Medium::Gba, k_gba, gba_look, "Minish Cap", None, None, "GBA");
        let mut g_spine = media::spine(text, Medium::Gba, k_gba, gba_look, "Minish Cap");
        case_patina::apply_front(&mut g_front, tier_gba, 0xBEEF42);
        case_patina::apply_spine(&mut g_spine, tier_gba, 0xBEEF42);
        if sealed {
            shrink_wrap::wrap(&mut g_front, media::shelf_scale() * k_gba, 0xBEEF42, shrink_wrap::Glare::Front);
            shrink_wrap::wrap(&mut g_spine, media::shelf_scale() * k_gba, 0xBEEF42, shrink_wrap::Glare::Spine);
        }
        let gfx = cx + (card_w - (g_front.w + 16 + g_spine.w)) / 2;
        let gfy = 418;
        art::soft_shadow(&mut c, gfx + 6, gfy + 8, g_front.w, g_front.h, 12, 0.45, (0, h as i32));
        art::blit(&mut c, &g_front, gfx, gfy, 256, (0, h as i32));
        art::blit(&mut c, &g_spine, gfx + g_front.w + 16, gfy + (g_front.h - g_spine.h) / 2, 256, (0, h as i32));
        text.draw(&mut c, Face::Body, 15, cx + 16, gfy + g_front.h + 28, 0xB8A692, "GBA front + spine");
    }

    save_png(out, w as u32, h as u32, &buf);
}

fn render_glint_board(text: &mut Text, out: &std::path::Path) {
    let (w, h) = (1280usize, 720usize);
    let mut buf = vec![0x140E0Cu32; w * h];
    let mut c = Canvas::new(&mut buf, w as u32, h as u32);

    text.draw(&mut c, Face::Title, 28, 40, 52, 0xF3E5C7, "LIVING CASES: 3-FRAME TILT GLINT SEQUENCE (0 EXTRA TEXTURES)");
    text.draw(&mut c, Face::Body, 18, 40, 82, 0xB8A692, "Specular light streak travels across plastic cases and gold-foil classics as turn angle changes");

    let rows = [
        ("PS1 JEWEL CASE (CLEAR PLASTIC)", Medium::Ps1, Look { color: 0x223B60, band: 0x162640, plastic: 0x202026, tape: false }, "Einhander", "PS1", false, false),
        ("SNES 100% CLASSIC (ANTIQUE GOLD FOIL)", Medium::Snes, Look { color: 0x3A2C56, band: 0x261C3B, plastic: 0x202026, tape: false }, "Chrono Trigger", "SNES", false, true),
    ];
    let angles = [
        ("TURN 0.25", 0.25f32),
        ("TURN 0.50 (PEAK)", 0.50f32),
        ("TURN 0.75", 0.75f32),
    ];

    let card_w = 384;
    let card_h = 278;
    let gap_x = 24;
    let gap_y = 22;

    for (ri, &(row_label, medium, look, title, sys, sealed, gold_foil)) in rows.iter().enumerate() {
        let ry = 108 + ri as i32 * (card_h + gap_y);
        let spine = media::spine(text, medium, 2.0, look, title);
        let mut front = media::front(text, medium, 2.0, look, title, None, None, sys);
        if gold_foil {
            case_patina::apply_front(&mut front, PatinaTier::Classic, 0xC0FFEE);
        }
        for (ci, &(ang_label, turned)) in angles.iter().enumerate() {
            let cx = 40 + ci as i32 * (card_w + gap_x);
            draw_panel(&mut c, cx, ry, card_w, card_h, 0x1C1512, 0x3D3029);
            let accent = if gold_foil { 0xE0AD4E } else { 0xF08A3E };
            c.rect(cx + 2, ry + 2, card_w - 4, 3, accent);
            text.draw(&mut c, Face::Title, 16, cx + 16, ry + 28, accent, ang_label);
            text.draw(&mut c, Face::Body, 14, cx + 16, ry + 48, 0xB8A692, row_label);

            let turn_scale = if medium == Medium::Snes { 1.15 } else { 1.45 };
            let turn = Turn {
                cx: (cx + card_w / 2) as f32,
                cy: (ry + card_h / 2 + 24) as f32,
                scale: turn_scale,
                turned,
                shade: 256,
            };
            let glint = case_patina::tilt_glint(medium, sealed, turned, gold_foil);
            art::draw_turning_glint(&mut c, &spine, &front, medium.size(), turn, glint, (ry + 52, ry + card_h - 8));
        }
    }

    save_png(out, w as u32, h as u32, &buf);
}

fn main() {
    let out_dir = PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| ".".into()));
    std::fs::create_dir_all(&out_dir).expect("mkdir out_dir");
    let mut text = Text::new();
    render_patina_board(&mut text, &out_dir.join("07-patina-comparison.png"));
    render_glint_board(&mut text, &out_dir.join("08-tilt-glint-sequence.png"));
    println!("rendered living shelf preview boards to {}", out_dir.display());
}
