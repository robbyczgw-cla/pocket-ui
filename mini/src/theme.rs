//! pocket-ui's looks for Allium's own menus (its list, and its menu in a game): one theme per Settings > Colours
//! choice (pocket-ui Cocoa, Olive, Famicom, Light, Rose, Berry, Lagoon, Honey, Firefly), turned on with Settings >
//! Home screen > pocket-ui mini, following the colours while it is on, and taken back with > Allium.
//!
//! How Allium (v1.0.2, `common::stylesheet`) keeps its theme: the chosen theme's name, nothing else, in
//! `<.allium>/state/theme` (written as the bare name, no line end); a theme is a folder `<card>/Themes/<name>/` with a
//! `stylesheet.json`. A font named in it is looked for in that folder first, then in Allium's own fonts, so each
//! theme carries Departure Mono itself. A missing or unknown name is Allium's own "Allium" theme. Allium's menu reads
//! both every time it opens, so nothing needs restarting.
//!
//! * **On:** the theme of the colours in use (`theme/pocket-ui <Colours>/` in the app's folder) is copied into
//!   `Themes/` where a file is missing or differs; the name Allium had (the file's bytes as they are, or that there was
//!   no file) is kept in the app's data folder, once; then the name is written through a temporary file.
//! * **Colours changed** (`follow`): with the home screen on and one of our themes chosen, the matching one is
//!   copied and chosen. The kept name is never touched, so it stays Allium's own after any number of changes.
//! * **Off:** the kept name goes back byte for byte, or the file goes when there was none; when the theme was changed
//!   in Allium's Settings meanwhile, that choice stays. The themes' folders stay in `Themes/` (pickable in Allium).

use std::path::{Path, PathBuf};

/// The themes' folder names in `Themes/` and the names Allium keeps, one per Settings > Colours choice.
pub const NAMES: [&str; 9] = [
    "pocket-ui Cocoa",
    "pocket-ui Olive",
    "pocket-ui Famicom",
    "pocket-ui Light",
    "pocket-ui Rose",
    "pocket-ui Berry",
    "pocket-ui Lagoon",
    "pocket-ui Honey",
    "pocket-ui Firefly",
];

/// The theme for the colours named `colours` (`settings::Colours::name`); Cocoa's for a name we have none for.
pub fn name(colours: &str) -> &'static str {
    NAMES.into_iter().find(|n| n.strip_prefix("pocket-ui ") == Some(colours)).unwrap_or(NAMES[0])
}

/// Allium's chosen theme (the file's bytes) is one of ours.
fn ours(chosen: Option<&[u8]>) -> bool {
    chosen.is_some_and(|b| NAMES.iter().any(|n| n.as_bytes() == b))
}

/// A theme's files, as the app's folder brings them.
pub const FILES: [&str; 3] = ["stylesheet.json", "DepartureMono-Regular.otf", "README.txt"];

/// The theme `name` in the app's folder.
pub fn source(pak: &Path, name: &str) -> PathBuf {
    pak.join("theme").join(name)
}

/// The app's folder: `$POCKET_MINI_PAK` (launch.sh), else where Allium's Apps keep it.
pub fn pak_of(sd: &Path) -> PathBuf {
    std::env::var_os("POCKET_MINI_PAK").map(PathBuf::from).unwrap_or_else(|| sd.join("Apps/pocket-ui mini.pak"))
}

/// Allium's file with the chosen theme's name.
pub fn state(allium_base: &Path) -> PathBuf {
    allium_base.join("state/theme")
}

/// Where the name Allium had is kept: its bytes, or a mark that there was no file.
fn kept(data: &Path) -> (PathBuf, PathBuf) {
    (data.join("allium-theme.kept"), data.join("allium-theme.none"))
}

fn read_opt(p: &Path) -> Result<Option<Vec<u8>>, String> {
    match std::fs::read(p) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

/// The theme `name`'s folder in `Themes/` as the app brings it: files missing or different are written (through a
/// temporary file each). Gives how many were written.
pub fn install(sd: &Path, pak: &Path, name: &str) -> Result<usize, String> {
    let from = source(pak, name);
    let to = sd.join("Themes").join(name);
    let mut wanted = Vec::new();
    for f in FILES {
        let b = std::fs::read(from.join(f)).map_err(|e| format!("the app's theme ({}): {e}", from.join(f).display()))?;
        wanted.push((f, b));
    }
    std::fs::create_dir_all(&to).map_err(|e| format!("{}: {e}", to.display()))?;
    let mut n = 0;
    for (f, b) in &wanted {
        let dest = to.join(f);
        if std::fs::read(&dest).ok().as_deref() == Some(&b[..]) {
            continue;
        }
        crate::home::put_mode(&dest, b, 0o644).map_err(|e| format!("{}: {e}", dest.display()))?;
        if std::fs::read(&dest).ok().as_deref() != Some(&b[..]) {
            return Err(format!("{} did not arrive", dest.display()));
        }
        n += 1;
    }
    Ok(n)
}

/// Allium's chosen theme: `name` (written only when it is not already).
fn choose(allium_base: &Path, had: Option<&[u8]>, name: &str) -> Result<(), String> {
    if had == Some(name.as_bytes()) {
        return Ok(());
    }
    let st = state(allium_base);
    if let Some(d) = st.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    crate::home::put_mode(&st, name.as_bytes(), 0o644).map_err(|e| format!("could not choose the theme: {e}"))
}

/// Allium's menus in the pocket-ui theme of `colours` (`settings::Colours::name`). Err: Allium's theme is as it was
/// (the line says why).
pub fn switch_on(sd: &Path, allium_base: &Path, pak: &Path, data: &Path, colours: &str) -> Result<String, String> {
    let name = name(colours);
    let written = install(sd, pak, name)?;
    let had = read_opt(&state(allium_base))?;
    let (k, none) = kept(data);
    if !k.exists() && !none.exists() {
        std::fs::create_dir_all(data).map_err(|e| format!("{}: {e}", data.display()))?;
        match &had {
            Some(b) => crate::home::put_mode(&k, b, 0o644),
            None => crate::home::put_mode(&none, b"", 0o644),
        }
        .map_err(|e| format!("could not keep Allium's theme: {e}"))?;
    }
    choose(allium_base, had.as_deref(), name)?;
    let was = had.map_or("none".to_string(), |b| format!("{:?}", String::from_utf8_lossy(&b)));
    Ok(format!("Allium's theme: {name} ({written} files written to Themes/{name}; Allium's was {was}, kept)"))
}

/// Settings > Colours changed to `colours`: with the home screen on (Allium's launcher at `allium_base` is our
/// wrapper) and one of our themes chosen by `switch_on` (Allium's name kept in `data`), Allium's menus take the
/// matching one (copied into `Themes/` where needed). Nothing happens with the home screen off or a theme picked in
/// Allium meanwhile; the kept name is never touched.
pub fn follow(sd: &Path, allium_base: &Path, pak: &Path, data: &Path, colours: &str) -> Result<String, String> {
    if !crate::home::is_on(allium_base) {
        return Ok("Allium's theme: the home screen is Allium's, left as it is".into());
    }
    let had = read_opt(&state(allium_base))?;
    let (k, none) = kept(data);
    if !ours(had.as_deref()) || !(k.exists() || none.exists()) {
        return Ok("Allium's theme: not chosen by pocket-ui mini, left as it is".into());
    }
    let name = name(colours);
    let written = install(sd, pak, name)?;
    choose(allium_base, had.as_deref(), name)?;
    Ok(format!("Allium's theme: {name} ({written} files written to Themes/{name})"))
}

/// Allium's theme as it was before `switch_on`. Ok also when nothing was kept (never switched by us).
pub fn switch_off(allium_base: &Path, data: &Path) -> Result<String, String> {
    let st = state(allium_base);
    let (k, none) = kept(data);
    let cur = read_opt(&st)?;
    let ours = ours(cur.as_deref());
    let note = if let Some(b) = read_opt(&k)? {
        if ours {
            crate::home::put_mode(&st, &b, 0o644).map_err(|e| format!("could not give Allium's theme back: {e}"))?;
        }
        let _ = std::fs::remove_file(&k);
        format!("{:?}", String::from_utf8_lossy(&b))
    } else if none.exists() {
        if ours {
            std::fs::remove_file(&st).map_err(|e| format!("could not give Allium's theme back: {e}"))?;
            crate::home::sync_dir(&st);
        }
        let _ = std::fs::remove_file(&none);
        "none (Allium's own)".to_string()
    } else {
        return Ok("Allium's theme: nothing kept, left as it is".into());
    };
    Ok(if ours { format!("Allium's theme back: {note}") } else { format!("Allium's theme: chosen in Allium meanwhile, kept ({note} dropped)") })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde::Deserialize;

    /// Allium v1.0.2's stylesheet (`common::stylesheet`), every field required here (Allium fills missing ones with
    /// its defaults, which would quietly mix its look into ours) and nothing unknown; colours as Allium reads them.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Sheet {
        wallpaper: Option<PathBuf>,
        ui: Ui,
        status_bar: StatusBar,
        button_hints: Hints,
        recents: Recents,
        games: Games,
        menu: Menu,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Font {
        path: PathBuf,
        size: u32,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Ui {
        margin_x: i32,
        margin_y: i32,
        list_margin: i32,
        padding_x: i32,
        padding_y: i32,
        ui_font: Font,
        text_color: Colour,
        text_stroke_color: Colour,
        background_color: Colour,
        highlight_color: Colour,
        highlight_text_color: Colour,
        highlight_text_stroke_color: Colour,
        disabled_color: Colour,
        tab_font_size: f32,
        tab_color: Colour,
        tab_stroke_color: Colour,
        tab_selected_color: Colour,
        tab_selected_stroke_color: Colour,
        stroke_width: u32,
        mirror_tabs_and_status: bool,
        tabs_backdrop_color: Colour,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct StatusBar {
        show_battery_level: bool,
        show_clock: bool,
        show_wifi: bool,
        font_size: f32,
        text_color: Colour,
        text_stroke_color: Colour,
        status_backdrop_color: Colour,
        hide_status_in_launcher: bool,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Hints {
        button_hint_font_size: f32,
        button_size: f32,
        button_text_font_size: f32,
        button_a_color: Colour,
        button_b_color: Colour,
        button_x_color: Colour,
        button_y_color: Colour,
        button_bg_color: Colour,
        button_text_color: Colour,
        text_color: Colour,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Recents {
        use_recents_carousel: bool,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Games {
        boxart_width: u32,
        boxart_underlay: bool,
        boxart_border_radius: f32,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Menu {
        background_color: Colour,
        guide_font: Font,
    }

    /// A colour as Allium's `Color` reads it: `#rrggbb` or `#rrggbbaa`; (0RGB, alpha).
    struct Colour(u32, u8);
    impl<'de> Deserialize<'de> for Colour {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            let s = String::deserialize(d)?;
            let h = s.strip_prefix('#').ok_or_else(|| serde::de::Error::custom("no #"))?;
            if !(h.len() == 6 || h.len() == 8) || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(serde::de::Error::custom(format!("{s}: not #rrggbb(aa)")));
            }
            let a = if h.len() == 8 { u8::from_str_radix(&h[6..], 16).unwrap() } else { 255 };
            Ok(Colour(u32::from_str_radix(&h[..6], 16).unwrap(), a))
        }
    }

    /// A theme's stylesheet in the repository's `pak/theme/`.
    fn sheet_text(name: &str) -> String {
        std::fs::read_to_string(format!("{}/pak/theme/{name}/stylesheet.json", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    fn sheet(name: &str) -> Sheet {
        serde_json::from_str(&sheet_text(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    /// One theme per Settings > Colours choice, and the theme the app falls back to is Cocoa's.
    #[test]
    fn every_colours_choice_has_its_theme() {
        let names: Vec<&str> = crate::settings::Colours::ALL.iter().map(|c| name(c.name())).collect();
        assert_eq!(names, NAMES);
        assert_eq!(name("Dark"), "pocket-ui Cocoa");
    }

    /// Every stylesheet reads as Allium v1.0.2 reads it, in the colours of its Settings > Colours choice
    /// (`settings::Colours::palette`), as the mini paints them: the page, its letters, a selected row in the key
    /// chips' colour with dark letters (the mini's selected Settings row), the buttons as the mini's key chips.
    #[test]
    fn each_theme_is_allium_s_stylesheet_in_its_colours() {
        for colours in crate::settings::Colours::ALL {
            let n = name(colours.name());
            let s = sheet(n);
            let c = colours.palette();
            let opaque = |x: &Colour| (x.1 == 255).then_some(x.0);
            assert_eq!(s.wallpaper, None);
            let pairs = [
                ("background", &s.ui.background_color, c.void),
                ("menu background", &s.menu.background_color, c.void),
                ("text", &s.ui.text_color, c.chalk),
                ("highlight", &s.ui.highlight_color, c.chip),
                ("highlight text", &s.ui.highlight_text_color, c.ink),
                ("disabled", &s.ui.disabled_color, c.off),
                ("tabs", &s.ui.tab_color, c.dust),
                ("selected tab", &s.ui.tab_selected_color, c.text),
                ("status bar", &s.status_bar.text_color, c.dust),
                ("A", &s.button_hints.button_a_color, c.chip),
                ("B", &s.button_hints.button_b_color, c.chip),
                ("X", &s.button_hints.button_x_color, c.chip),
                ("Y", &s.button_hints.button_y_color, c.chip),
                // START, SELECT, the D-pad: Allium writes the button text colour on these too.
                ("other buttons", &s.button_hints.button_bg_color, c.chip),
                ("letters on the buttons", &s.button_hints.button_text_color, c.ink),
                ("hints", &s.button_hints.text_color, c.chalk),
            ];
            for (what, got, want) in pairs {
                assert_eq!(opaque(got), Some(want), "{n}: {what}");
            }
            // No outlines: pixel letters stay crisp.
            assert_eq!(s.ui.stroke_width, 0);
            for k in [&s.ui.text_stroke_color, &s.ui.highlight_text_stroke_color, &s.ui.tab_stroke_color, &s.ui.tab_selected_stroke_color, &s.status_bar.text_stroke_color] {
                assert_eq!(k.1, 0, "{n}");
            }
            assert_eq!(s.ui.ui_font.path, PathBuf::from("DepartureMono-Regular.otf"));
            assert_eq!(s.menu.guide_font.path, PathBuf::from("DepartureMono-Regular.otf"));
            // The same layout in all of them: only the colours differ.
            let strip = |t: String| t.lines().map(|l| if l.contains("\"#") { l.split('#').next().unwrap().to_string() } else { l.to_string() }).collect::<Vec<_>>();
            assert_eq!(strip(sheet_text(n)), strip(sheet_text(NAMES[0])), "{n}");
        }
    }

    /// Every letter size Allium works out from a sheet (its `as u32` included), for each of the themes.
    fn sizes(s: &Sheet) -> Vec<(&'static str, u32)> {
        let ui = s.ui.ui_font.size;
        let hint = (ui as f32 * s.button_hints.button_hint_font_size) as u32;
        let button = ui as f32 * s.button_hints.button_hint_font_size * s.button_hints.button_size;
        vec![
            ("ui_font", ui),
            ("guide_font", s.menu.guide_font.size),
            ("tabs", (ui as f32 * s.ui.tab_font_size) as u32),
            ("status bar", (ui as f32 * s.status_bar.font_size) as u32),
            ("button hints", hint),
            ("letters on the buttons", (button * s.button_hints.button_text_font_size) as u32),
        ]
    }

    fn departure_mono() -> Vec<u8> {
        std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../assets/fonts/DepartureMono-Regular.otf")).unwrap()
    }

    /// Departure Mono's pixel is 50 of its units and Allium sizes a font by ascent minus descent (700 units: rusttype's
    /// `Scale::uniform`), so a size is on the font's pixel grid at multiples of 14: 42 is 3 screen pixels per font pixel,
    /// 28 is 2. Every size Allium works out from each theme's sheet lands on one of them.
    #[test]
    fn every_letter_size_allium_works_out_is_on_departure_mono_s_pixel_grid() {
        let font = departure_mono();
        let hhea = hhea(&font);
        assert_eq!(hhea, (550, -150), "Departure Mono's ascent and descent");
        let per_px = 50u32;
        let line = (hhea.0 - hhea.1) as u32;
        let on_grid = |size: u32| (size * per_px) % line == 0;
        for n in NAMES {
            let s = sheet(n);
            for (what, size) in sizes(&s) {
                assert!(on_grid(size), "{n}: {what}: {size} is between Departure Mono's pixels");
            }
            assert_eq!((s.ui.ui_font.size, s.menu.guide_font.size, sizes(&s)[4].1), (42, 28, 28), "{n}");
        }
    }

    /// The letters as Allium draws them, at every size of every sheet: Departure Mono scaled as rusttype's
    /// `Scale::uniform(size)` scales it (ascent minus descent = `size` pixels; fontdue's size is the em, so `size` x
    /// units per em / 700), each glyph at a whole pixel. Every pixel of every glyph is fully on or fully off: no
    /// blurry edge pixel anywhere in the line.
    #[test]
    fn every_theme_s_letters_land_whole_on_screen_pixels() {
        let bytes = departure_mono();
        let font = fontdue::Font::from_bytes(&bytes[..], fontdue::FontSettings::default()).unwrap();
        let upem = u16::from_be_bytes(head_upem(&bytes)) as f32;
        let line = "pocket-ui mini: Settings, Themes & Games 0123456789 ABCDEFGHIJKLMNOPQRSTUVWXYZ abcdefghijklmnopqrstuvwxyz ÄÖÜäöüß éèêàçñ ()[]{}<>/\\?!+-=_.,;:'\"%";
        for n in NAMES {
            for (what, size) in sizes(&sheet(n)) {
                let px = size as f32 * upem / 700.0;
                let (mut blurry, mut lit, mut x) = (Vec::new(), 0usize, 0.0f32);
                for ch in line.chars() {
                    let (m, cover) = font.rasterize(ch, px);
                    assert!(m.advance_width.fract() == 0.0, "{n}: {what} {size}: '{ch}' advances {}", m.advance_width);
                    let soft = cover.iter().filter(|&&a| a != 0 && a != 255).count();
                    if soft > 0 {
                        blurry.push(format!("'{ch}' at x {x}: {soft} pixels"));
                    }
                    lit += cover.iter().filter(|&&a| a == 255).count();
                    x += m.advance_width;
                }
                assert!(lit > 1000, "{n}: {what}: nothing drawn");
                assert!(blurry.is_empty(), "{n}: {what} at {size}: {}", blurry.join(", "));
            }
        }
        // The check sees blur where there is some: between the grid's sizes the edges are soft.
        let (_, cover) = font.rasterize('A', 33.0 * upem / 700.0);
        assert!(cover.iter().any(|&a| a != 0 && a != 255), "33 is between the pixels");
    }

    /// A font's units per em from its `head` table.
    fn head_upem(f: &[u8]) -> [u8; 2] {
        let n = u16::from_be_bytes([f[4], f[5]]) as usize;
        let at = (0..n).map(|i| 12 + 16 * i).find(|&r| &f[r..r + 4] == b"head").unwrap();
        let o = u32::from_be_bytes(f[at + 8..at + 12].try_into().unwrap()) as usize;
        [f[o + 18], f[o + 19]]
    }

    /// (ascent, descent) from a font's `hhea` table.
    fn hhea(f: &[u8]) -> (i16, i16) {
        let n = u16::from_be_bytes([f[4], f[5]]) as usize;
        let at = (0..n).map(|i| 12 + 16 * i).find(|&r| &f[r..r + 4] == b"hhea").unwrap();
        let o = u32::from_be_bytes(f[at + 8..at + 12].try_into().unwrap()) as usize;
        (i16::from_be_bytes([f[o + 4], f[o + 5]]), i16::from_be_bytes([f[o + 6], f[o + 7]]))
    }

    pub fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mini-theme-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// The app's folder with its themes, as make-dist.sh packs it.
    pub fn pak_with_theme(sd: &Path) -> PathBuf {
        let pak = sd.join("Apps/pocket-ui mini.pak");
        for n in NAMES {
            let t = source(&pak, n);
            std::fs::create_dir_all(&t).unwrap();
            let repo = format!("{}/pak/theme/{n}", env!("CARGO_MANIFEST_DIR"));
            std::fs::copy(format!("{repo}/stylesheet.json"), t.join("stylesheet.json")).unwrap();
            std::fs::copy(format!("{repo}/README.txt"), t.join("README.txt")).unwrap();
            std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/../assets/fonts/DepartureMono-Regular.otf"), t.join("DepartureMono-Regular.otf")).unwrap();
        }
        pak
    }

    /// On: the theme in Themes/, Allium's file names it; off: Allium's file byte for byte as before. Both when Allium
    /// had a theme chosen and when it had none (its own); twice on keeps the first kept name.
    #[test]
    fn on_chooses_the_colours_theme_and_off_gives_allium_s_theme_back_byte_for_byte() {
        for had in [Some(&b"Allium Dark"[..]), None] {
            let d = temp(if had.is_some() { "had" } else { "none" });
            let (sd, data) = (d.join("sd"), d.join("sd/.pocket-mini"));
            let base = sd.join(".allium");
            let pak = pak_with_theme(&sd);
            if let Some(b) = had {
                std::fs::create_dir_all(base.join("state")).unwrap();
                std::fs::write(state(&base), b).unwrap();
            }
            switch_on(&sd, &base, &pak, &data, "Cocoa").unwrap();
            assert_eq!(std::fs::read(state(&base)).unwrap(), b"pocket-ui Cocoa");
            for f in FILES {
                assert_eq!(std::fs::read(sd.join("Themes/pocket-ui Cocoa").join(f)).unwrap(), std::fs::read(source(&pak, "pocket-ui Cocoa").join(f)).unwrap(), "{f}");
            }
            switch_on(&sd, &base, &pak, &data, "Cocoa").unwrap();
            switch_off(&base, &data).unwrap();
            assert_eq!(std::fs::read(state(&base)).ok().as_deref(), had, "Allium's theme as it was");
            let left: Vec<_> = std::fs::read_dir(&data).unwrap().flatten().map(|e| e.file_name()).collect();
            assert!(left.is_empty(), "nothing kept after off: {left:?}");
            // Off again: nothing kept, nothing touched.
            switch_off(&base, &data).unwrap();
            assert_eq!(std::fs::read(state(&base)).ok().as_deref(), had);
            std::fs::remove_dir_all(&d).unwrap();
        }
    }

    /// A theme chosen in Allium while the home screen was ours stays chosen after off; a changed theme file in Themes/
    /// is written again at the next on; no theme in the app's folder: nothing changes.
    #[test]
    fn a_theme_chosen_meanwhile_stays_and_a_missing_theme_changes_nothing() {
        let d = temp("meanwhile");
        let (sd, data) = (d.join("sd"), d.join("sd/.pocket-mini"));
        let base = sd.join(".allium");
        let pak = pak_with_theme(&sd);
        std::fs::create_dir_all(base.join("state")).unwrap();
        std::fs::write(state(&base), "Old").unwrap();
        switch_on(&sd, &base, &pak, &data, "Cocoa").unwrap();
        std::fs::write(state(&base), "Picked").unwrap();
        switch_off(&base, &data).unwrap();
        assert_eq!(std::fs::read_to_string(state(&base)).unwrap(), "Picked");
        std::fs::write(sd.join("Themes/pocket-ui Cocoa/stylesheet.json"), "{}").unwrap();
        assert!(switch_on(&sd, &base, &pak, &data, "Cocoa").unwrap().contains("1 files written"));
        assert_eq!(std::fs::read_to_string(sd.join("Themes/pocket-ui Cocoa/stylesheet.json")).unwrap(), sheet_text("pocket-ui Cocoa"));
        switch_off(&base, &data).unwrap();
        assert_eq!(std::fs::read_to_string(state(&base)).unwrap(), "Picked");
        std::fs::remove_dir_all(source(&pak, "pocket-ui Cocoa")).unwrap();
        assert!(switch_on(&sd, &base, &pak, &data, "Cocoa").is_err());
        assert_eq!(std::fs::read_to_string(state(&base)).unwrap(), "Picked");
        assert!(!data.join("allium-theme.kept").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// With the home screen on, Allium's theme follows every Colours change (the theme copied where missing); off
    /// gives Allium's own theme back byte for byte after any number of changes, and on again keeps it again. With
    /// the home screen off, or a theme picked in Allium meanwhile, a Colours change leaves Allium's theme alone.
    #[test]
    fn allium_s_theme_follows_the_colours_and_off_still_gives_the_original_back() {
        for had in [Some(&b"Allium Dark\n"[..]), None] {
            let d = temp(if had.is_some() { "follow-had" } else { "follow-none" });
            let (sd, data) = (d.join("sd"), d.join("sd/.pocket-mini"));
            let base = sd.join(".allium");
            let pak = pak_with_theme(&sd);
            std::fs::create_dir_all(base.join("bin")).unwrap();
            std::fs::write(base.join("bin/allium-launcher"), b"\x7fELF Allium's own launcher").unwrap();
            if let Some(b) = had {
                std::fs::create_dir_all(base.join("state")).unwrap();
                std::fs::write(state(&base), b).unwrap();
            }
            let chosen = || std::fs::read(state(&base)).ok();
            // Home screen off: Colours changes leave Allium's theme alone.
            follow(&sd, &base, &pak, &data, "Famicom").unwrap();
            assert_eq!(chosen().as_deref(), had);
            assert!(!sd.join("Themes").exists());
            crate::home::switch_on(&base).unwrap();
            follow(&sd, &base, &pak, &data, "Famicom").unwrap();
            assert_eq!(chosen().as_deref(), had, "on, but no theme of ours chosen yet: left");
            for round in 0..2 {
                switch_on(&sd, &base, &pak, &data, "Olive").unwrap();
                assert_eq!(chosen().unwrap(), b"pocket-ui Olive");
                for colours in ["Famicom", "Light", "Cocoa", "Olive", "Famicom"] {
                    follow(&sd, &base, &pak, &data, colours).unwrap();
                    let n = name(colours);
                    assert_eq!(chosen().unwrap(), n.as_bytes(), "{round}: {colours}");
                    for f in FILES {
                        assert_eq!(std::fs::read(sd.join("Themes").join(n).join(f)).unwrap(), std::fs::read(source(&pak, n).join(f)).unwrap(), "{n}: {f}");
                    }
                }
                switch_off(&base, &data).unwrap();
                assert_eq!(chosen().as_deref(), had, "{round}: Allium's theme byte for byte");
                assert_eq!(std::fs::read_dir(&data).unwrap().count(), 0, "{round}: nothing kept after off");
            }
            // A theme picked in Allium while the home screen is ours stays through Colours changes and off.
            switch_on(&sd, &base, &pak, &data, "Light").unwrap();
            std::fs::write(state(&base), "Picked").unwrap();
            follow(&sd, &base, &pak, &data, "Cocoa").unwrap();
            assert_eq!(chosen().unwrap(), b"Picked");
            switch_off(&base, &data).unwrap();
            assert_eq!(chosen().unwrap(), b"Picked");
            std::fs::remove_dir_all(&d).unwrap();
        }
    }
}
