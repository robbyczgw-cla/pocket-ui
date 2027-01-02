//! Shared colours of the shelf design (see docs/DESIGN.md).
//!
//! Two layers:
//! - The constants (`VOID`, `CHALK`, ...) are the dark design. Overlays drawn over a game picture or over any
//!   screen use them directly and stay dark in both appearances: the OSD, notices, toasts, the power menu, and
//!   pocket-core's in-game overlays (pocket-core never sets an appearance).
//! - `pal()` is the palette of the appearance in use (Settings > Look > Appearance), the dark or light one of the
//!   colours in use (Settings > Look > Theme, `Colours`: Cocoa uses `DARK` and `LIGHT` in Barlow, `retro::COCOA` in Retro), or a mix of the two
//!   while the screen crossfades from one to the other. Every full screen of pocket-ui (the shelf in its four looks,
//!   the game card, Settings, the manual, setup, the switcher) takes its colours from it. The colours' `Scheme` also
//!   tints the Cabinet's wood, its shelves' name plates and the light of its slot (`scheme`); box art, the cases'
//!   art and the systems' stripes keep theirs.

use std::cell::Cell;
use std::sync::Arc;

use crate::gfx::mix;

pub const VOID: u32 = 0x000000;
pub const SPINE: u32 = 0x1f1f22;
pub const LABEL: u32 = 0xece9e1;
pub const INK: u32 = 0x151515;
pub const CHALK: u32 = 0xd9d6ce;
pub const DUST: u32 = 0x8a877f;
pub const KEYCAP: u32 = 0x2a2a2e;
pub const ALERT: u32 = 0xe0705c;

pub const MARGIN: i32 = 72;
pub const STRIPE: i32 = 12;

/// The colours of one appearance. Field names follow the design tokens; `t` says where the palette sits
/// between dark (0) and light (255), for `pick`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    /// Page background.
    pub void: u32,
    /// Unselected spine, row and tile.
    pub spine: u32,
    /// The pulled-out paper label (and anything selected the same way).
    pub label: u32,
    /// Text on the label.
    pub ink: u32,
    /// Main text on the page.
    pub chalk: u32,
    /// Secondary text and hints on the page.
    pub dust: u32,
    /// Key caps of the hints, the selected look's frame.
    pub keycap: u32,
    /// Errors.
    pub alert: u32,
    /// Text on an `alert` band (a row asking to confirm something that can't be undone).
    pub on_alert: u32,
    /// Secondary text on the label.
    pub label_dust: u32,
    /// Rows that can't be used right now.
    pub off: u32,
    /// Strong text in the Settings style lists (white on dark).
    pub text: u32,
    /// Text in the status, heading and hint pills.
    pub soft: u32,
    /// Explanations under a headline (Battery).
    pub quiet: u32,
    /// Status, heading and hint pills; scroll bar tracks.
    pub pill: u32,
    /// The key chips in the hint pill and scroll bar thumbs; their letters are `pill`.
    pub chip: u32,
    /// The band of the selected row in the Settings style lists.
    pub band: u32,
    /// The name pill of the selected row; its text is `ink`.
    pub select: u32,
    /// Favorites, "Playing? Press Y".
    pub amber: u32,
    /// A starred game's star next to page text.
    pub star: u32,
    /// Split: the page, and the unselected names.
    pub split_bg: u32,
    pub split_dim: u32,
    /// The bright end of the dark design's white text on coloured cards and panels; dark text in light.
    pub on_wash: u32,
    pub t: u8,
}

pub const DARK: Palette = Palette {
    void: VOID,
    spine: SPINE,
    label: LABEL,
    ink: INK,
    chalk: CHALK,
    dust: DUST,
    keycap: KEYCAP,
    alert: ALERT,
    on_alert: INK,
    label_dust: 0x5a5852,
    off: 0x4a4945,
    text: 0xffffff,
    // The neutrals lean warm, like the paper and the walnut of the shelf (2026-10-29, docs/DESIGN.md "Colour roles"):
    // the pills, their chips and the band were cool greys, the selected name a bluish white.
    soft: 0xd2cec6,
    quiet: 0xaaa79f,
    pill: 0x272523,
    chip: 0x938e85,
    band: 0x77736b,
    // The selected row's name is on the pulled-out label's paper, as everywhere on the shelf.
    select: LABEL,
    amber: 0xd39a2c,
    star: 0xf2c14e,
    split_bg: 0x12161b,
    split_dim: 0xaab3bd,
    on_wash: 0xffffff,
    t: 0,
};

/// Warm paper: an off-white page, spines a shade darker, the label a brighter sheet with ink on it.
pub const LIGHT: Palette = Palette {
    void: 0xf3efe7,
    spine: 0xe6e1d6,
    label: 0xfffdf8,
    ink: 0x1a1916,
    chalk: 0x2b2925,
    dust: 0x625e56,
    keycap: 0xdcd6ca,
    alert: 0xa63a28,
    on_alert: 0xfffdf8,
    label_dust: 0x5f5b53,
    off: 0xa8a397,
    text: 0x1f1d1a,
    soft: 0x3c3a35,
    quiet: 0x57534c,
    pill: 0xe3ded3,
    chip: 0x5e5a53,
    band: 0xcfc8ba,
    select: 0xfffdf8,
    amber: 0x8f5e0c,
    star: 0xb07a12,
    split_bg: 0xece7dd,
    split_dim: 0x58544d,
    on_wash: 0x1f1d1a,
    t: 255,
};

impl Palette {
    /// `a` mixed towards `b` by `t` (0–255), field by field.
    pub fn mixed(a: &Palette, b: &Palette, t: u8) -> Palette {
        let m = |x: u32, y: u32| mix(x, y, t as u32);
        Palette {
            void: m(a.void, b.void),
            spine: m(a.spine, b.spine),
            label: m(a.label, b.label),
            ink: m(a.ink, b.ink),
            chalk: m(a.chalk, b.chalk),
            dust: m(a.dust, b.dust),
            keycap: m(a.keycap, b.keycap),
            alert: m(a.alert, b.alert),
            on_alert: m(a.on_alert, b.on_alert),
            label_dust: m(a.label_dust, b.label_dust),
            off: m(a.off, b.off),
            text: m(a.text, b.text),
            soft: m(a.soft, b.soft),
            quiet: m(a.quiet, b.quiet),
            pill: m(a.pill, b.pill),
            chip: m(a.chip, b.chip),
            band: m(a.band, b.band),
            select: m(a.select, b.select),
            amber: m(a.amber, b.amber),
            star: m(a.star, b.star),
            split_bg: m(a.split_bg, b.split_bg),
            split_dim: m(a.split_dim, b.split_dim),
            on_wash: m(a.on_wash, b.on_wash),
            t: ((a.t as u32 * (255 - t as u32) + b.t as u32 * t as u32) / 255) as u8,
        }
    }

    /// One colour that has no token of its own: `dark` in the dark appearance, `light` in the light one.
    pub fn pick(&self, dark: u32, light: u32) -> u32 {
        mix(dark, light, self.t as u32)
    }

    /// True once the palette is more light than dark.
    pub fn is_light(&self) -> bool {
        self.t >= 128
    }
}

thread_local! {
    /// The palette in use and the cache stamp (`cache_stamp`) it was mixed from.
    static CURRENT: Cell<(Palette, u64)> = const { Cell::new((DARK, 0)) };
    /// The active scheme and the cache stamp it was resolved from (lock-free hit path).
    static CACHED_SCHEME: Cell<(Scheme, u64)> = const { Cell::new((WARM, 0)) };
}

/// Lock-free cache stamp combining theme generation, custom-theme flag, Retro/Barlow style, and built-in `Colours`.
#[inline]
fn cache_stamp() -> u64 {
    let gen = theme_gen() as u64;
    let custom = u64::from(has_custom_theme());
    let retro = u64::from(crate::retro::on());
    let c = colours() as u64;
    (gen << 17) | (custom << 16) | (retro << 8) | c
}

/// Resolves the active `Scheme` on a thread-local cache miss.
fn resolve_scheme() -> Scheme {
    if has_custom_theme() {
        if let Some(ct) = custom_theme() {
            return ct.scheme;
        }
    }
    let c = colours();
    if crate::retro::on() {
        *crate::retro::scheme(c)
    } else {
        *c.scheme()
    }
}

/// The palette in use. Dark until `set_blend` says otherwise (and always in pocket-core); mixed again from the new
/// colours' when Settings → Look → Theme changed them (lock-free atomic generation check on every hit).
pub fn pal() -> Palette {
    let stamp = cache_stamp();
    CURRENT.with(|c| {
        let (p, made) = c.get();
        if made == stamp {
            return p;
        }
        let s = scheme();
        let p = Palette::mixed(&s.dark, &s.light, p.t);
        c.set((p, stamp));
        p
    })
}

/// Sets the palette in use: 0 dark, 255 light, anything between while crossfading.
pub fn set_blend(t: u8) {
    let stamp = cache_stamp();
    let s = scheme();
    CURRENT.with(|c| c.set((Palette::mixed(&s.dark, &s.light, t), stamp)));
}

/// Runs `f` with the palette at `t` (0 dark, 255 light) and puts the one in use back afterwards.
pub fn scoped<R>(t: u8, f: impl FnOnce() -> R) -> R {
    let before = CURRENT.with(Cell::get);
    set_blend(t);
    let out = f();
    CURRENT.with(|c| c.set(before));
    out
}

/// Settings → Look → **Theme** (called Colours until 0.9.1): sixteen sets shared across Barlow and Retro (eleven colour
/// sets and five rooms), each with dark and light palettes and matching Cabinet wood, plates and slot light. Cocoa is
/// the default (`DARK`/`LIGHT` in Barlow, `retro::COCOA` in Retro; legacy `"warm"` in settings.json migrates to Cocoa);
/// Pea brings monochrome handheld greens to both styles; OLED Black keeps true `#000000` panels with warm ivory ink;
/// the four console sets lean on classic handheld/console colours without their names; Rose, Berry, Lagoon and Honey
/// are soft, low-glare pages with one hue carried through. Every text pair is checked for WCAG AA in both styles and
/// both appearances (the tests below).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Colours {
    /// Paper and walnut in Barlow; warm brown, cream and tangerine in Retro.
    #[default]
    #[serde(alias = "warm")]
    Cocoa,
    /// Four greens of a classic monochrome handheld screen.
    Pea,
    /// True black for OLED screens, with warm ivory ink and amber accents.
    OledBlack,
    /// A deep indigo with lilac, like a small cube-shaped console.
    IndigoCube,
    /// A grey handheld's plastic with its dark green.
    GreyBrick,
    /// Green on black.
    GreenX,
    /// Grey plastic with a deep blue.
    BlueStation,
    /// Dusty pink and cream, a soft rosewood stain.
    Rose,
    /// Deep crimson and warm blush paper.
    Berry,
    /// Sea turquoise over cool mint paper.
    Lagoon,
    /// Golden ochre on warm buttery paper.
    Honey,
    /// The 1980s den: umber plaster over honey-teak wainscoting (`era_room`).
    Eighties,
    /// The 1990s late evening: midnight slate, a black-ash hi-fi rack (`era_room`).
    Nineties,
    /// The 2000s studio: sky-pearl walls, a brushed-aluminium cabinet (`era_room`).
    TwoThousands,
    /// Cherry wood shelves and a lakeside cabin (`era_room`).
    Firefly,
    NightExpress,
}

impl Colours {
    pub const ALL: [Colours; 16] = [
        Colours::Cocoa,
        Colours::Pea,
        Colours::OledBlack,
        Colours::IndigoCube,
        Colours::GreyBrick,
        Colours::GreenX,
        Colours::BlueStation,
        Colours::Rose,
        Colours::Berry,
        Colours::Lagoon,
        Colours::Honey,
        Colours::Eighties,
        Colours::Nineties,
        Colours::TwoThousands,
        Colours::Firefly,
        Colours::NightExpress,
    ];

    /// The value on the Theme row, identical in Barlow and Retro.
    pub fn label(self) -> &'static str {
        match self {
            Colours::Cocoa => "Cocoa",
            Colours::Pea => "Pea",
            Colours::OledBlack => "OLED Black",
            Colours::IndigoCube => "Indigo Cube",
            Colours::GreyBrick => "Grey Brick",
            Colours::GreenX => "Green X",
            Colours::BlueStation => "Blue Station",
            Colours::Rose => "Rose",
            Colours::Berry => "Berry",
            Colours::Lagoon => "Lagoon",
            Colours::Honey => "Honey",
            Colours::Eighties => "80s",
            Colours::Nineties => "90s",
            Colours::TwoThousands => "2000s",
            Colours::Firefly => "Firefly",
            Colours::NightExpress => "Night Express",
        }
    }

    /// The line under the Theme row in setup.
    pub fn blurb(self) -> &'static str {
        match self {
            Colours::Cocoa if crate::retro::on() => "Cocoa: warm brown and cream, a tangerine selection.",
            Colours::Cocoa => "Paper and walnut, the shelf's own colours.",
            Colours::Pea => "Pea: the four greens of an old handheld's screen.",
            Colours::OledBlack => "True black for OLED screens, with warm ivory ink.",
            Colours::IndigoCube => "Deep indigo with lilac, like a little cube of a console.",
            Colours::GreyBrick => "Grey handheld plastic with its dark green.",
            Colours::GreenX => "Bright green on black.",
            Colours::BlueStation => "Grey plastic with a deep blue.",
            Colours::Rose => "Dusty pink and cream, like a rosewood shelf.",
            Colours::Berry => "Deep berry red on warm blush paper.",
            Colours::Lagoon => "Sea turquoise over cool mint paper.",
            Colours::Honey => "Golden honey on warm, buttery paper.",
            Colours::Eighties => "An 80s den: teak panels, a warm lamp, records.",
            Colours::Nineties => "A 90s late evening: slate walls, a desk lamp, a hi-fi.",
            Colours::TwoThousands => "A 2000s studio: sky-pearl walls, brushed aluminium, a lava lamp.",
            Colours::Firefly => "Cherry wood and a cabin by the lake.",
            Colours::NightExpress => "A seat by the window on a mountain train.",
        }
    }

    /// The era room this set paints behind the Cabinet and the Shelf, if it is one of the era themes.
    pub fn era(self) -> Option<crate::era_room::Era> {
        match self {
            Colours::Eighties => Some(crate::era_room::Era::Eighties),
            Colours::Nineties => Some(crate::era_room::Era::Nineties),
            Colours::TwoThousands => Some(crate::era_room::Era::TwoThousands),
            Colours::Firefly => Some(crate::era_room::Era::Firefly),
            Colours::NightExpress => Some(crate::era_room::Era::NightExpress),
            _ => None,
        }
    }

    pub fn step(self, forward: bool) -> Colours {
        // Android without the `handheld` feature (the player's build, android/player) paints no room; Linux and Android's handheld view do.
        self.step_on(forward, cfg!(all(target_os = "android", not(feature = "handheld"))))
    }

    /// `step` among the sets this app offers: the Mobile view leaves out the era sets, whose room only the Shelf and the
    /// Cabinet paint (Linux and Android's handheld view, `app_cabinet::paint_backdrop_at`).
    pub fn step_on(self, forward: bool, no_room: bool) -> Colours {
        let offered: Vec<Colours> = Colours::ALL.into_iter().filter(|c| !no_room || c.era().is_none()).collect();
        let n = offered.len();
        // An era set chosen in the handheld view, read by the Mobile view: the next is the first set, the one before the last.
        let Some(i) = offered.iter().position(|c| *c == self) else { return offered[if forward { 0 } else { n - 1 }] };
        offered[if forward { (i + 1) % n } else { (i + n - 1) % n }]
    }

    fn from_u8(v: u8) -> Colours {
        Colours::ALL.get(v as usize).copied().unwrap_or(Colours::Cocoa)
    }

    /// Resolves the unified active theme from saved `settings.json` fields.
    ///
    /// Legacy files saved `"colours"` (Barlow, previously `"warm"` by default) and `"retro_colours"`
    /// separately. When `"font"` is Retro and a legacy `"retro_colours"` value is present, that Retro
    /// choice wins so upgrading players keep the theme they were viewing; otherwise `"colours"` wins.
    pub fn resolve_saved(
        font: crate::font_style::FontStyle,
        colours: Option<Colours>,
        retro_colours: Option<Colours>,
    ) -> Colours {
        if font == crate::font_style::FontStyle::Retro {
            retro_colours.or(colours).unwrap_or_default()
        } else {
            colours.unwrap_or_default()
        }
    }

    /// `POCKETUI_COLOURS=cocoa|pea|oled-black|indigo-cube|grey-brick|green-x|blue-station|rose|berry|lagoon|honey|eighties|nineties|two-thousands|firefly|night-express`
    /// (`warm` is accepted as an alias for `cocoa`): overrides settings.json for snapshots and tests.
    pub fn from_env() -> Option<Colours> {
        let v = std::env::var("POCKETUI_COLOURS").ok()?;
        serde_json::from_str(&format!("\"{}\"", v.trim().to_ascii_lowercase())).ok()
    }

    /// The Barlow style's `Scheme` for this theme (`retro::scheme` returns the Retro style's).
    pub fn scheme(self) -> &'static Scheme {
        match self {
            Colours::Cocoa => &WARM,
            Colours::Pea => &PEA,
            Colours::OledBlack => &OLED_BLACK,
            Colours::IndigoCube => &INDIGO_CUBE,
            Colours::GreyBrick => &GREY_BRICK,
            Colours::GreenX => &GREEN_X,
            Colours::BlueStation => &BLUE_STATION,
            Colours::Rose => &ROSE,
            Colours::Berry => &BERRY,
            Colours::Lagoon => &LAGOON,
            Colours::Honey => &HONEY,
            Colours::Eighties => &EIGHTIES,
            Colours::Nineties => &NINETIES,
            Colours::TwoThousands => &TWO_THOUSANDS,
            Colours::Firefly => &FIREFLY,
            Colours::NightExpress => &NIGHT_EXPRESS,
        }
    }
}

/// The active theme, shared across Barlow and Retro (process wide; per thread in unit tests). Cocoa until settings.json is read.
#[cfg(not(test))]
static COLOURS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
#[cfg(not(test))]
static THEME_GEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
#[cfg(not(test))]
static HAS_CUSTOM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(not(test))]
static ACTIVE_CUSTOM: std::sync::RwLock<Option<Arc<crate::custom_theme::CustomTheme>>> = std::sync::RwLock::new(None);

#[cfg(test)]
thread_local! {
    static COLOURS: std::sync::atomic::AtomicU8 = const { std::sync::atomic::AtomicU8::new(0) };
    static THEME_GEN: std::sync::atomic::AtomicU32 = const { std::sync::atomic::AtomicU32::new(1) };
    static HAS_CUSTOM: std::sync::atomic::AtomicBool = const { std::sync::atomic::AtomicBool::new(false) };
    static ACTIVE_CUSTOM: std::cell::RefCell<Option<Arc<crate::custom_theme::CustomTheme>>> = const { std::cell::RefCell::new(None) };
}

/// Monotonic generation counter incremented whenever the active custom theme changes or reloads.
pub fn theme_gen() -> u32 {
    #[cfg(not(test))]
    { THEME_GEN.load(std::sync::atomic::Ordering::Acquire) }
    #[cfg(test)]
    { THEME_GEN.with(|v| v.load(std::sync::atomic::Ordering::Acquire)) }
}

/// True when a custom JSON theme is currently active.
pub fn has_custom_theme() -> bool {
    #[cfg(not(test))]
    { HAS_CUSTOM.load(std::sync::atomic::Ordering::Acquire) }
    #[cfg(test)]
    { HAS_CUSTOM.with(|v| v.load(std::sync::atomic::Ordering::Acquire)) }
}

fn bump_theme_gen() {
    #[cfg(not(test))]
    THEME_GEN.fetch_add(1, std::sync::atomic::Ordering::Release);
    #[cfg(test)]
    THEME_GEN.with(|v| v.fetch_add(1, std::sync::atomic::Ordering::Release));
}

pub fn set_colours(c: Colours) {
    #[cfg(not(test))]
    COLOURS.store(c as u8, std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    COLOURS.with(|v| v.store(c as u8, std::sync::atomic::Ordering::Relaxed));
    if has_custom_theme() {
        set_custom_theme(None);
    }
}

/// Activates or clears a custom JSON theme (`themes/*.json`). Bumps the lock-free generation stamp so every
/// thread's palette, scheme, wood, and backdrop caches refresh cleanly on the next call.
pub fn set_custom_theme(theme: Option<Arc<crate::custom_theme::CustomTheme>>) {
    if let Some(ref t) = theme {
        #[cfg(not(test))]
        COLOURS.store(t.base as u8, std::sync::atomic::Ordering::Relaxed);
        #[cfg(test)]
        COLOURS.with(|v| v.store(t.base as u8, std::sync::atomic::Ordering::Relaxed));
    }
    let is_some = theme.is_some();
    #[cfg(not(test))]
    {
        *ACTIVE_CUSTOM.write().unwrap_or_else(|e| e.into_inner()) = theme;
        HAS_CUSTOM.store(is_some, std::sync::atomic::Ordering::Release);
    }
    #[cfg(test)]
    {
        ACTIVE_CUSTOM.with(|slot| *slot.borrow_mut() = theme);
        HAS_CUSTOM.with(|v| v.store(is_some, std::sync::atomic::Ordering::Release));
    }
    bump_theme_gen();
}

/// Returns the active custom theme if one is installed and selected.
pub fn custom_theme() -> Option<Arc<crate::custom_theme::CustomTheme>> {
    if !has_custom_theme() {
        return None;
    }
    #[cfg(not(test))]
    { ACTIVE_CUSTOM.read().unwrap_or_else(|e| e.into_inner()).clone() }
    #[cfg(test)]
    { ACTIVE_CUSTOM.with(|slot| slot.borrow().clone()) }
}

/// Returns the active custom theme's slug, if any.
pub fn custom_theme_slug() -> Option<String> {
    custom_theme().map(|t| t.slug.clone())
}

/// Display label for Settings › Look › Theme: custom theme's name when active, else the built-in label.
pub fn active_theme_label() -> String {
    if let Some(t) = custom_theme() {
        return t.name.clone();
    }
    colours().label().to_string()
}

/// Optional custom cabinet wood texture (`wood.png`) of the active custom theme.
pub fn custom_wood_texture() -> Option<Arc<crate::cabinet_art::Pic>> {
    custom_theme().and_then(|t| t.wood_texture.clone())
}

/// Optional custom shelf/cabinet wallpaper (`wallpaper.png`) of the active custom theme.
pub fn custom_wallpaper() -> Option<Arc<crate::custom_theme::WallpaperPic>> {
    custom_theme().and_then(|t| t.wallpaper.clone())
}

/// True when the active custom theme provides its own wallpaper.
pub fn has_custom_wallpaper() -> bool {
    custom_wallpaper().is_some()
}

/// `POCKETUI_CUSTOM_THEME=<slug>`: overrides settings.json for snapshots and tests.
pub fn custom_theme_from_env() -> Option<String> {
    let v = std::env::var("POCKETUI_CUSTOM_THEME").ok()?;
    let slug = v.trim().to_ascii_lowercase();
    crate::custom_theme::valid_slug(&slug).then_some(slug)
}

/// The room in use (`era_room`): shared across Barlow and Retro. Disabled when a custom wallpaper replaces the wall.
pub fn era_now() -> Option<crate::era_room::Era> {
    if has_custom_wallpaper() {
        return None;
    }
    colours().era()
}

pub fn colours() -> Colours {
    #[cfg(not(test))]
    let v = COLOURS.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    let v = COLOURS.with(|v| v.load(std::sync::atomic::Ordering::Relaxed));
    Colours::from_u8(v)
}

/// The colours in use: their palettes and what they give the Cabinet (lock-free thread-local generation cache).
pub fn scheme() -> Scheme {
    let stamp = cache_stamp();
    CACHED_SCHEME.with(|c| {
        let (s, made) = c.get();
        if made == stamp {
            return s;
        }
        let s = resolve_scheme();
        c.set((s, stamp));
        s
    })
}

/// Cache key combining the active colour scheme ID (or custom theme generation) and the current blended page colour
/// (`void`), so two schemes sharing true `#000000` (Cocoa dark and OLED Black dark) or reloaded custom themes never
/// reuse each other's stained wood or room light caches.
pub fn page_key() -> u32 {
    let id = if has_custom_theme() {
        128 + ((theme_gen().wrapping_mul(2) + u32::from(crate::retro::on())) % 127)
    } else {
        let c = colours() as u32;
        if crate::retro::on() { 100 + c } else { c }
    };
    (id << 24) | (pal().void & 0x00ff_ffff)
}

/// One set of colours: the dark and the light palette, and the Cabinet's.
#[derive(Clone, Copy, Debug)]
pub struct Scheme {
    pub dark: Palette,
    pub light: Palette,
    /// The colour the Cabinet's wood is stained towards, dark and light page (`stain` how much, 0 none to 255), its
    /// grain and shading kept (`cabinet_art::wood`).
    pub wood: [u32; 2],
    pub stain: u8,
    /// A shelf's name plate: the holder, the card in it and the name on the card.
    pub holder: u32,
    pub card: u32,
    pub card_ink: u32,
    /// The light of the console's slot when a game goes in.
    pub lamp: u32,
}

pub const WARM: Scheme = Scheme { dark: DARK, light: LIGHT, wood: [0, 0], stain: 0, holder: 0x8a7350, card: 0xe6dfcf, card_ink: 0x3a3026, lamp: 0xfff4d8 };

/// Pea in Barlow: warm olive-moss dark surfaces with pale pea-cream labels, and sunlit monochrome-LCD pea parchment by day.
pub const PEA: Scheme = Scheme {
    dark: Palette {
        void: 0x182010,
        spine: 0x2a371b,
        label: 0xe3eca8,
        ink: 0x12190b,
        chalk: 0xd9e4a2,
        dust: 0x9eb265,
        keycap: 0x334421,
        alert: 0xe89248,
        on_alert: 0x12190b,
        label_dust: 0x3b4d22,
        off: 0x526430,
        text: 0xedf4c4,
        soft: 0xd9e4a2,
        quiet: 0xaab974,
        pill: 0x222d15,
        chip: 0xa4ba60,
        band: 0x455926,
        select: 0xe3eca8,
        amber: 0xc2d85a,
        star: 0xe5f078,
        split_bg: 0x1d2614,
        split_dim: 0xa8b970,
        on_wash: 0xedf4c4,
        t: 0,
    },
    light: Palette {
        void: 0xe2eab4,
        spine: 0xcfd998,
        label: 0xf6fad6,
        ink: 0x11180a,
        chalk: 0x1c2611,
        dust: 0x3f4e22,
        keycap: 0xbdcb82,
        alert: 0x8f3314,
        on_alert: 0xf6fad6,
        label_dust: 0x3b4b1f,
        off: 0x8d9a5c,
        text: 0x141b0c,
        soft: 0x273416,
        quiet: 0x394820,
        pill: 0xd2dd99,
        chip: 0x2e4216,
        band: 0xb4c676,
        select: 0xf6fad6,
        amber: 0x38540f,
        star: 0x4c6b15,
        split_bg: 0xd8e2a3,
        split_dim: 0x394820,
        on_wash: 0x141b0c,
        t: 255,
    },
    wood: [0x3b4a22, 0x9cae5e],
    stain: 210,
    holder: 0x5d7034,
    card: 0xcdd89a,
    card_ink: 0x182010,
    lamp: 0xdfe8ac,
};

/// True `#000000` OLED dark palette with warm ivory ink, hairline dark surfaces, and warm amber-copper accents;
/// in Light appearance, high-contrast ivory paper with obsidian labels so every screen stays razor sharp.
pub const OLED_BLACK: Scheme = Scheme {
    dark: Palette {
        void: 0x000000,
        spine: 0x101013,
        label: 0xf2ece0,
        ink: 0x12100d,
        chalk: 0xefeae0,
        dust: 0x9c968b,
        keycap: 0x1a1a1f,
        alert: 0xe8735e,
        on_alert: 0x12100d,
        label_dust: 0x595348,
        off: 0x464440,
        text: 0xf7f3ea,
        soft: 0xd8d3c8,
        quiet: 0xb2aca0,
        pill: 0x0e0e11,
        chip: 0xd99b52,
        band: 0x5a3e22,
        select: 0xf2ece0,
        amber: 0xe3a14e,
        star: 0xf5be58,
        split_bg: 0x060608,
        split_dim: 0xb0aaa0,
        on_wash: 0xffffff,
        t: 0,
    },
    light: Palette {
        void: 0xf7f5f0,
        spine: 0xe8e4db,
        label: 0x1a1816,
        ink: 0xf7f3ea,
        chalk: 0x1e1c19,
        dust: 0x544f47,
        keycap: 0xdcd7cc,
        alert: 0xa63a28,
        on_alert: 0xfffdf8,
        label_dust: 0xcfc9bc,
        off: 0x9e988e,
        text: 0x141210,
        soft: 0x2b2824,
        quiet: 0x4c4740,
        pill: 0xe6e1d7,
        chip: 0x6b441a,
        band: 0xd8ccb8,
        select: 0x1a1816,
        amber: 0x854d12,
        star: 0xa66314,
        split_bg: 0xefeae0,
        split_dim: 0x4d4841,
        on_wash: 0x141210,
        t: 255,
    },
    wood: [0x24201c, 0x70665c],
    stain: 235,
    holder: 0x9c7244,
    card: 0xefe9dd,
    card_ink: 0x1c1814,
    lamp: 0xffd8a6,
};

pub const INDIGO_CUBE: Scheme = Scheme {
    dark: Palette {
        void: 0x15103a,
        spine: 0x2a2262,
        label: 0xe9e2ff,
        ink: 0x1a1240,
        chalk: 0xe0dbf7,
        dust: 0xa59ed4,
        keycap: 0x3a3080,
        alert: 0xf0786a,
        on_alert: INK,
        label_dust: 0x584c8c,
        off: 0x50489a,
        text: 0xffffff,
        soft: 0xdcd6f5,
        quiet: 0xb7b0df,
        pill: 0x251d5a,
        chip: 0xaa9cf0,
        band: 0x6448cc,
        select: 0xe9e2ff,
        amber: 0xc6aaff,
        star: 0xffd166,
        split_bg: 0x1b1546,
        split_dim: 0xb8b0e4,
        on_wash: 0xffffff,
        t: 0,
    },
    light: Palette {
        void: 0xe8e3fb,
        spine: 0xd7cff5,
        label: 0xfbf9ff,
        ink: 0x17152b,
        chalk: 0x27243f,
        dust: 0x544a86,
        keycap: 0xc9bff0,
        alert: 0xa63a28,
        on_alert: 0xfffdf8,
        label_dust: 0x544a86,
        off: 0xa4a0bf,
        text: 0x1c1a30,
        soft: 0x37334f,
        quiet: 0x4d4480,
        pill: 0xd8d0f6,
        chip: 0x4b3a9c,
        band: 0xbfb1f0,
        select: 0xfbf9ff,
        amber: 0x5a2fb8,
        star: 0x6f45d6,
        split_bg: 0xe0daf8,
        split_dim: 0x4d4480,
        on_wash: 0x1c1a30,
        t: 255,
    },
    wood: [0x4a3a96, 0x9d90dc],
    stain: 200,
    holder: 0x8a78e0,
    card: 0xece6ff,
    card_ink: 0x2a1f5a,
    lamp: 0xd8c8ff,
};

pub const GREY_BRICK: Scheme = Scheme {
    dark: Palette {
        void: 0x1b1f12,
        spine: 0x303624,
        label: 0xcfe0a8,
        ink: 0x151815,
        chalk: 0xd3d6cc,
        dust: 0x9aa092,
        keycap: 0x3a4130,
        alert: ALERT,
        on_alert: INK,
        label_dust: 0x4a5536,
        off: 0x4c5340,
        text: 0xffffff,
        soft: 0xcfd2c8,
        quiet: 0xb0b5a6,
        pill: 0x2a3020,
        chip: 0x9bbc0f,
        band: 0x3f6a2a,
        select: 0xcfe0a8,
        amber: 0x9bbc0f,
        star: 0xc8d84a,
        split_bg: 0x20251a,
        split_dim: 0xa9b2a0,
        on_wash: 0xffffff,
        t: 0,
    },
    light: Palette {
        void: 0xdbe3bf,
        spine: 0xcbd4ad,
        label: 0xf3f7e4,
        ink: 0x1a1c18,
        chalk: 0x272a25,
        dust: 0x484d40,
        keycap: 0xbcc59d,
        alert: 0xa63a28,
        on_alert: 0xfffdf8,
        label_dust: 0x484d40,
        off: 0x9fa196,
        text: 0x1d201b,
        soft: 0x363a33,
        quiet: 0x434839,
        pill: 0xcdd5af,
        chip: 0x285428,
        band: 0xb2c78c,
        select: 0xf3f7e4,
        amber: 0x355f10,
        star: 0x4f7514,
        split_bg: 0xd2dab4,
        split_dim: 0x434839,
        on_wash: 0x1d201b,
        t: 255,
    },
    wood: [0x7d805e, 0xb9bf92],
    stain: 225,
    holder: 0x306230,
    card: 0xcadc9f,
    card_ink: 0x0f380f,
    lamp: 0xe8ffd0,
};

pub const GREEN_X: Scheme = Scheme {
    dark: Palette {
        void: 0x07170c,
        spine: 0x14281a,
        label: 0x86dc66,
        ink: 0x0a140a,
        chalk: 0xd6e6d2,
        dust: 0x86a083,
        keycap: 0x1e3c25,
        alert: ALERT,
        on_alert: INK,
        label_dust: 0x24461d,
        off: 0x40563f,
        text: 0xffffff,
        soft: 0xcfe0ca,
        quiet: 0xa0b39b,
        pill: 0x11261a,
        chip: 0x5fbf3f,
        band: 0x1f6b1f,
        select: 0x86dc66,
        amber: 0x9bf00b,
        star: 0xb4ff3a,
        split_bg: 0x0b1d10,
        split_dim: 0x9fb59a,
        on_wash: 0xffffff,
        t: 0,
    },
    light: Palette {
        void: 0xdff1d6,
        spine: 0xcde6c1,
        label: 0xffffff,
        ink: 0x101a10,
        chalk: 0x1f2a1f,
        dust: 0x4a5747,
        keycap: 0xbfdcb2,
        alert: 0xa63a28,
        on_alert: 0xfffdf8,
        label_dust: 0x4a5747,
        off: 0x9fab9b,
        text: 0x162016,
        soft: 0x2f3a2e,
        quiet: 0x465344,
        pill: 0xd1e7c6,
        chip: 0x0b650b,
        band: 0xb5dca8,
        select: 0xffffff,
        amber: 0x1b6f10,
        star: 0x2e8b1f,
        split_bg: 0xd6ebcc,
        split_dim: 0x465344,
        on_wash: 0x162016,
        t: 255,
    },
    wood: [0x1f5a2a, 0xa8d49a],
    stain: 230,
    holder: 0x107c10,
    card: 0xe2f2dc,
    card_ink: 0x0b2a0b,
    lamp: 0xc8ffb0,
};

pub const BLUE_STATION: Scheme = Scheme {
    dark: Palette {
        void: 0x0d1628,
        spine: 0x1d283c,
        label: 0xdfe4ec,
        ink: 0x11141b,
        chalk: 0xd8dce3,
        dust: 0x9298a4,
        keycap: 0x2b3752,
        alert: ALERT,
        on_alert: INK,
        label_dust: 0x4c5466,
        off: 0x48536a,
        text: 0xffffff,
        soft: 0xd0d4dc,
        quiet: 0xa9aeb8,
        pill: 0x18223a,
        chip: 0x8fb0f0,
        band: 0x1d4fb8,
        select: 0xdfe4ec,
        amber: 0x4d9bff,
        star: 0x8cc0ff,
        split_bg: 0x111b2e,
        split_dim: 0xb0b6c0,
        on_wash: 0xffffff,
        t: 0,
    },
    light: Palette {
        void: 0xdae4f4,
        spine: 0xc8d4ea,
        label: 0xf7f9fc,
        ink: 0x12151c,
        chalk: 0x232733,
        dust: 0x4b5262,
        keycap: 0xbac8e2,
        alert: 0xa63a28,
        on_alert: 0xfffdf8,
        label_dust: 0x4b5262,
        off: 0x9da3b0,
        text: 0x1a1e28,
        soft: 0x343a48,
        quiet: 0x454c5b,
        pill: 0xccd7ec,
        chip: 0x00308a,
        band: 0xa9c0ee,
        select: 0xf7f9fc,
        amber: 0x0a46b0,
        star: 0x1a5ad0,
        split_bg: 0xd1dcf0,
        split_dim: 0x454c5b,
        on_wash: 0x1a1e28,
        t: 255,
    },
    wood: [0x5c6678, 0xb7c0d0],
    stain: 230,
    holder: 0x1d4fb8,
    card: 0xe6e9f0,
    card_ink: 0x162036,
    lamp: 0xcfe0ff,
};

/// Night Express. Bottle green lacquer, brass fittings and burgundy velvet.
pub const NIGHT_EXPRESS: Scheme = Scheme {
    dark: Palette {
        void: 0x062b31, spine: 0x143835, label: 0xffc66b, ink: 0x1b2527,
        chalk: 0xfff3cd, dust: 0xa9dad7, keycap: 0x325755, alert: 0xff947f,
        on_alert: 0x1b2527, label_dust: 0x523128, off: 0x588582,
        text: 0xfff3cd, soft: 0xfff3cd, quiet: 0xb9dbcf, pill: 0x124346,
        chip: 0xffc66b, band: 0x17574e, select: 0xffc66b, amber: 0xffbd4e,
        star: 0xffbd4e, split_bg: 0x0b3335, split_dim: 0xbce1d7,
        on_wash: 0xfff7e6, t: 0,
    },
    light: Palette {
        void: 0xfff2d6, spine: 0xf3ddbf, label: 0x823044, ink: 0xfff5dd,
        chalk: 0x103538, dust: 0x26555a, keycap: 0xe9c99c, alert: 0x9b2828,
        on_alert: 0xfff5dd, label_dust: 0xffeac8, off: 0xaf907e,
        text: 0x103538, soft: 0x103538, quiet: 0x4d4c38, pill: 0xd0e3d6,
        chip: 0x823044, band: 0xa6d1bc, select: 0x823044, amber: 0x924020,
        star: 0xa34c1e, split_bg: 0xf6e7c9, split_dim: 0x37534b,
        on_wash: 0x103538, t: 255,
    },
    wood: [0x984829, 0xd28148],
    stain: 218,
    holder: 0xb86a3f,
    card: 0xffdfa1,
    card_ink: 0x412034,
    lamp: 0xffbc50,
};

/// Firefly: cherry boards, a spruce enamel hint bar and brass keys. The focus changes
/// from lamplight on deep violet to a berry red label on warm paper.
pub const FIREFLY: Scheme = Scheme {
    dark: Palette {
        void: 0x19152e,
        spine: 0x312741,
        label: 0xffc365,
        ink: 0x291832,
        chalk: 0xffefd0,
        dust: 0xb9e8d8,
        keycap: 0x334557,
        alert: 0xff8979,
        on_alert: 0x291832,
        label_dust: 0x583139,
        off: 0x66556e,
        text: 0xfff6df,
        soft: 0xffefd0,
        quiet: 0xdec5d8,
        pill: 0x16363e,
        chip: 0xffce79,
        band: 0x67334c,
        select: 0xffc365,
        amber: 0xffaa78,
        star: 0xffdf77,
        split_bg: 0x221b36,
        split_dim: 0xead6e8,
        on_wash: 0xfff9e9,
        t: 0,
    },
    light: Palette {
        void: 0xffefd3,
        spine: 0xefd6bd,
        label: 0x92294a,
        ink: 0xfff8dc,
        chalk: 0x321d37,
        dust: 0x154044,
        keycap: 0xebc99e,
        alert: 0x9b2828,
        on_alert: 0xfffbe6,
        label_dust: 0xffeac8,
        off: 0xaf907e,
        text: 0x271930,
        soft: 0x173739,
        quiet: 0x674253,
        pill: 0xc5e2ce,
        chip: 0x83334b,
        band: 0xf6b67d,
        select: 0x92294a,
        amber: 0x924020,
        star: 0x9b4416,
        split_bg: 0xf9e4ca,
        split_dim: 0x493441,
        on_wash: 0x23162a,
        t: 255,
    },
    wood: [0xa4523f, 0xe9a364],
    stain: 218,
    holder: 0xb86a3f,
    card: 0xffdfa1,
    card_ink: 0x412034,
    lamp: 0xffda73,
};

/// The 80s den (05.12.2026 era-room review): umber plaster, cream text, honey teak; by day cream linen and golden oak.
/// The selected name stays on light paper with dark letters, as the label it shares `ink` with.
pub const EIGHTIES: Scheme = Scheme {
    dark: Palette {
        void: 0x181711,
        text: 0xf5ead4,
        chalk: 0xdfd2b8,
        dust: 0xa8987e,
        pill: 0x2a1d13,
        soft: 0xe8dac0,
        chip: 0xc78a44,
        select: 0xf2e2c2,
        label: 0xf2e2c2,
        ink: 0x1a120a,
        band: 0x302216,
        amber: 0xffb84d,
        split_bg: 0x1d1a12,
        ..DARK
    },
    light: Palette {
        void: 0xe8dec9,
        text: 0x23180e,
        chalk: 0x352516,
        dust: 0x4e3e2e,
        pill: 0xdfd0b6,
        soft: 0x2d1f12,
        chip: 0x4a311c,
        band: 0xcbb999,
        amber: 0x944e06,
        label: 0xfffcf5,
        select: 0xfffcf5,
        ink: 0x23180e,
        split_bg: 0xe8dfcc,
        ..LIGHT
    },
    wood: [0xb07a3e, 0xd9ab6c],
    stain: 170,
    holder: 0xba8648,
    card: 0xf2e4cc,
    card_ink: 0x3a210f,
    lamp: 0xffe39c,
};

/// The 90s late evening (05.12.2026 era-room review, refined 07.12.2026): midnight indigo-charcoal, cool silver text,
/// a matte black-ash rack; by afternoon overcast cool pewter grey with a deep midnight-slate selection pill.
pub const NINETIES: Scheme = Scheme {
    dark: Palette {
        void: 0x0f0f18,
        spine: 0x1c1d2a,
        keycap: 0x262838,
        text: 0xf0f1f8,
        chalk: 0xd3d5e4,
        dust: 0x9497b0,
        quiet: 0xa7aac2,
        pill: 0x1b1c2c,
        soft: 0xdde0ef,
        chip: 0x9e9cc8,
        select: 0xeaeaf5,
        label: 0xeaeaf5,
        ink: 0x11121f,
        label_dust: 0x454760,
        band: 0x272940,
        amber: 0xffc259,
        split_bg: 0x131420,
        split_dim: 0xaeb2ca,
        ..DARK
    },
    light: Palette {
        void: 0xdedfe3,
        spine: 0xcfd1d8,
        keycap: 0xc2c5ce,
        text: 0x161824,
        chalk: 0x232638,
        dust: 0x34384c,
        quiet: 0x41455c,
        pill: 0xcaccd4,
        soft: 0x1b1e2e,
        chip: 0x363a52,
        band: 0xb8bbc8,
        amber: 0x854904,
        label: 0x2a2e45,
        select: 0x2a2e45,
        ink: 0xf7f8fc,
        label_dust: 0xcfd3e6,
        split_bg: 0xd5d7de,
        split_dim: 0x3e4257,
        ..LIGHT
    },
    wood: [0x2e2e36, 0x626570],
    stain: 235,
    holder: 0x525466,
    card: 0xebecf2,
    card_ink: 0x161824,
    lamp: 0xffc259,
};

/// The 2000s studio (05.12.2026 era-room review, refined 07.12.2026): luminous pearl and brushed steel with a teal-cyan
/// studio accent by day, deep ocean-teal steel with aqua highlights by night; the cabinet is brushed aluminium
/// (`era_room::metal`), so its wood colours here only tint what is still wood.
pub const TWO_THOUSANDS: Scheme = Scheme {
    dark: Palette {
        void: 0x071a21,
        spine: 0x112b35,
        keycap: 0x183844,
        text: 0xedf9fc,
        chalk: 0xcce8f0,
        dust: 0x86b2bf,
        quiet: 0x9ec4d0,
        pill: 0x0e2a36,
        soft: 0xdbf2f8,
        chip: 0x4dd5e8,
        select: 0xdff7fb,
        label: 0xdff7fb,
        ink: 0x061b23,
        label_dust: 0x24515e,
        band: 0x143b4a,
        amber: 0x4be6f5,
        split_bg: 0x0a212a,
        split_dim: 0x9bc4d0,
        ..DARK
    },
    light: Palette {
        void: 0xc6e9f2,
        spine: 0xb2dce8,
        keycap: 0x9ecfe0,
        text: 0x07202a,
        chalk: 0x0e2d3a,
        dust: 0x1b4351,
        quiet: 0x204856,
        pill: 0xb0d9e6,
        soft: 0x092430,
        chip: 0x064f63,
        band: 0x86c4d8,
        amber: 0x05546a,
        alert: 0x9c3222,
        label: 0x065166,
        select: 0x065166,
        ink: 0xffffff,
        label_dust: 0xd4f2f8,
        split_bg: 0xbce3ee,
        split_dim: 0x1d4654,
        ..LIGHT
    },
    wood: [0x5a7888, 0x9fd0df],
    stain: 210,
    holder: 0x4b879c,
    card: 0xecf8fb,
    card_ink: 0x082834,
    lamp: 0x80eaf7,
};

/// The four soft colour themes (Rose, Berry, Lagoon, Honey): each a warm, low-glare page with one hue carried through the
/// spines, the selection band, the key chips, the favourites' colour and the Cabinet's stain, plate and slot light.
pub const ROSE: Scheme = Scheme {
    dark: Palette {
        void: 0x1e1317,
        spine: 0x33212a,
        label: 0xf7e3ea,
        ink: 0x2a1219,
        chalk: 0xf1dfe5,
        dust: 0xc29fab,
        keycap: 0x47303b,
        alert: 0xf0786a,
        on_alert: INK,
        label_dust: 0x6a4553,
        off: 0x5e4551,
        text: 0xffffff,
        soft: 0xedd8df,
        quiet: 0xcbabb6,
        pill: 0x2c1c23,
        chip: 0xeeaacb,
        band: 0x95467a,
        select: 0xf7e3ea,
        amber: 0xf4a6c8,
        star: 0xffc9d8,
        split_bg: 0x24171c,
        split_dim: 0xcfb2bc,
        on_wash: 0xffffff,
        t: 0,
    },
    light: Palette {
        void: 0xfbedf4,
        spine: 0xf2dce7,
        label: 0xfffbfc,
        ink: 0x1f1216,
        chalk: 0x2e1d23,
        dust: 0x6e4c58,
        keycap: 0xe8ced6,
        alert: 0xa63a28,
        on_alert: 0xfffdf8,
        label_dust: 0x6a4955,
        off: 0xb59ea7,
        text: 0x24161b,
        soft: 0x3d2a31,
        quiet: 0x5e4450,
        pill: 0xf3dfe9,
        chip: 0x8c3862,
        band: 0xedbfd6,
        select: 0xfffbfc,
        amber: 0x9a2e58,
        star: 0xb23c68,
        split_bg: 0xf6e4ec,
        split_dim: 0x5e4450,
        on_wash: 0x24161b,
        t: 255,
    },
    wood: [0x7a4058, 0xdcaabf],
    stain: 190,
    holder: 0xb06a8c,
    card: 0xfbe8ee,
    card_ink: 0x4a1c2e,
    lamp: 0xffd6e6,
};

pub const BERRY: Scheme = Scheme {
    dark: Palette {
        void: 0x1d0e11,
        spine: 0x33191e,
        label: 0xf6e3e2,
        ink: 0x241010,
        chalk: 0xefdcdc,
        dust: 0xc09699,
        keycap: 0x4a242a,
        alert: 0xffa06a,
        on_alert: INK,
        label_dust: 0x6b3a40,
        off: 0x5c3a3f,
        text: 0xffffff,
        soft: 0xebd5d6,
        quiet: 0xcaa4a7,
        pill: 0x2b1418,
        chip: 0xee8c80,
        band: 0x962424,
        select: 0xf6e3e2,
        amber: 0xf58a78,
        star: 0xffc46b,
        split_bg: 0x231114,
        split_dim: 0xcbabae,
        on_wash: 0xffffff,
        t: 0,
    },
    light: Palette {
        void: 0xf6e5e1,
        spine: 0xecd1cc,
        label: 0xfffbfa,
        ink: 0x1e1010,
        chalk: 0x2d1b1b,
        dust: 0x6d4545,
        keycap: 0xe7cac7,
        alert: 0x8f4a00,
        on_alert: 0xfffdf8,
        label_dust: 0x6a4343,
        off: 0xb39c9a,
        text: 0x241514,
        soft: 0x3e2726,
        quiet: 0x5e3e3e,
        pill: 0xeed5d0,
        chip: 0x8e1f26,
        band: 0xe6aea8,
        select: 0xfffbfa,
        amber: 0x9e1b32,
        star: 0xb3263c,
        split_bg: 0xf1ddd9,
        split_dim: 0x5e3e3e,
        on_wash: 0x241514,
        t: 255,
    },
    wood: [0x6e2228, 0xd09a94],
    stain: 200,
    holder: 0x9a2b30,
    card: 0xf8e4e4,
    card_ink: 0x4a1018,
    lamp: 0xffc8b4,
};

pub const LAGOON: Scheme = Scheme {
    dark: Palette {
        void: 0x0a1918,
        spine: 0x16302d,
        label: 0xdff5ef,
        ink: 0x0c1a18,
        chalk: 0xd9ece8,
        dust: 0x8fb3ab,
        keycap: 0x1f423d,
        alert: 0xf0786a,
        on_alert: INK,
        label_dust: 0x3a5f58,
        off: 0x3e5a55,
        text: 0xffffff,
        soft: 0xd2e6e1,
        quiet: 0xa6c4bd,
        pill: 0x12282a,
        chip: 0x5fd3bd,
        band: 0x17706a,
        select: 0xdff5ef,
        amber: 0x5fe0c8,
        star: 0xa8f0e0,
        split_bg: 0x0d1f1e,
        split_dim: 0xa9c6bf,
        on_wash: 0xffffff,
        t: 0,
    },
    light: Palette {
        void: 0xe3f4f0,
        spine: 0xcfe9e3,
        label: 0xfafffd,
        ink: 0x0e1a18,
        chalk: 0x1d2b29,
        dust: 0x435a55,
        keycap: 0xbfe0d8,
        alert: 0xa63a28,
        on_alert: 0xfffdf8,
        label_dust: 0x435a55,
        off: 0x98ada8,
        text: 0x152321,
        soft: 0x2c3d3a,
        quiet: 0x3f5550,
        pill: 0xd2ebe5,
        chip: 0x0b5f58,
        band: 0xa8dcd2,
        select: 0xfafffd,
        amber: 0x0a6a60,
        star: 0x12807a,
        split_bg: 0xd8eee9,
        split_dim: 0x3f5550,
        on_wash: 0x152321,
        t: 255,
    },
    wood: [0x1e5a52, 0x9fd6c8],
    stain: 210,
    holder: 0x1f8a7c,
    card: 0xe4f6f1,
    card_ink: 0x093a35,
    lamp: 0xc4fff0,
};

pub const HONEY: Scheme = Scheme {
    dark: Palette {
        void: 0x1c160b,
        spine: 0x302719,
        label: 0xf6ead0,
        ink: 0x221a0c,
        chalk: 0xf0e6cf,
        dust: 0xbfae8a,
        keycap: 0x463a20,
        alert: 0xf0786a,
        on_alert: INK,
        label_dust: 0x66532c,
        off: 0x5e5038,
        text: 0xffffff,
        soft: 0xece0c6,
        quiet: 0xcab896,
        pill: 0x2a2215,
        chip: 0xe8c060,
        band: 0x86661a,
        select: 0xf6ead0,
        amber: 0xf2c14e,
        star: 0xffd86b,
        split_bg: 0x221b10,
        split_dim: 0xcdbd9c,
        on_wash: 0xffffff,
        t: 0,
    },
    light: Palette {
        void: 0xfaf1d8,
        spine: 0xf0e0b8,
        label: 0xfffcf1,
        ink: 0x1d170a,
        chalk: 0x2c2412,
        dust: 0x66542c,
        keycap: 0xe8d5a4,
        alert: 0xa63a28,
        on_alert: 0xfffdf8,
        label_dust: 0x625130,
        off: 0xb3a582,
        text: 0x231c0e,
        soft: 0x3d3220,
        quiet: 0x5b4a27,
        pill: 0xf2e3bc,
        chip: 0x765608,
        band: 0xecd08a,
        select: 0xfffcf1,
        amber: 0x7a5306,
        star: 0x8f660a,
        split_bg: 0xf5e9c8,
        split_dim: 0x5b4a27,
        on_wash: 0x231c0e,
        t: 255,
    },
    wood: [0x8a6420, 0xdcc07a],
    stain: 170,
    holder: 0xb88a24,
    card: 0xf8ecc8,
    card_ink: 0x4a3606,
    lamp: 0xffe6a8,
};

/// WCAG 2 relative luminance of a 0RGB colour.
pub fn luminance(c: u32) -> f64 {
    let ch = |s: u32| {
        let v = ((c >> s) & 0xff) as f64 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * ch(16) + 0.7152 * ch(8) + 0.0722 * ch(0)
}

/// WCAG 2 contrast ratio of two colours (1 to 21).
pub fn contrast(a: u32, b: u32) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every text/background pair of the palette that a screen paints: the text token, the background token, and where.
    /// A new token for text or for something text sits on belongs here, so its contrast is checked in both
    /// appearances. Not here: `off` (rows that can't be used, which WCAG exempts), `star` (a mark, not text), and text
    /// on a system's colour (`on_wash` on cards and panels, Split's selected name on its bar): those backgrounds are
    /// the systems' stripes, not palette tokens.
    fn pairs(p: &Palette) -> Vec<(&'static str, u32, u32)> {
        vec![
            // The page: titles, meta lines, the top line, hint labels, Settings-style lists, explanations, notes.
            ("chalk on the page", p.chalk, p.void),
            ("dust on the page", p.dust, p.void),
            ("text on the page", p.text, p.void),
            ("quiet text on the page", p.quiet, p.void),
            ("alert on the page", p.alert, p.void),
            ("amber on the page", p.amber, p.void),
            // Spines: titles, the count or system at the right end, Curator's rows on the card, the Lens's counts.
            ("chalk on a spine", p.chalk, p.spine),
            ("dust on a spine", p.dust, p.spine),
            // The pulled-out label and every row selected the same way.
            ("ink on the label", p.ink, p.label),
            ("label dust on the label", p.label_dust, p.label),
            // The quieter part of a selected row (`kit::selection`): the pause menu's slot "‹ 3 ›", a pad's second line.
            // Retro's selection is its orange or green bar, where the slot digit was 2.4:1 (Mini V2, 06.11.2026).
            ("label dust on the selection", p.label_dust, p.select),
            // Hints: the key letter in its cap; the status corner and hint pills; their key chips.
            ("chalk on a key cap", p.chalk, p.keycap),
            ("pill text on a pill", p.soft, p.pill),
            ("key letters on a key chip", p.pill, p.chip),
            // The selected row of the Settings-style lists: the name on its pill, the value on the band.
            ("ink on the selected row's name pill", p.ink, p.select),
            ("text on the selected row's band", p.text, p.band),
            ("text on an alert band", p.on_alert, p.alert),
            // Split: names and meta, the top line.
            ("Split: names on the page", p.text, p.split_bg),
            ("Split: unselected names", p.split_dim, p.split_bg),
            ("Split: the top line", p.dust, p.split_bg),
        ]
    }

    #[test]
    fn contrast_of_known_colours() {
        assert!((contrast(0xffffff, 0x000000) - 21.0).abs() < 0.01);
        assert!((contrast(0x777777, 0x777777) - 1.0).abs() < 0.001);
    }

    /// WCAG AA (4.5:1) for every pair, in both appearances, without exceptions: on a 3.92" panel held at arm's length
    /// even the 36 px values read like small text.
    #[test]
    fn every_text_pair_is_readable_wcag_aa_in_dark_and_light() {
        let mut low = Vec::new();
        for c in Colours::ALL {
            let s = c.scheme();
            for (look, p) in [("dark", &s.dark), ("light", &s.light)] {
                for (what, fg, bg) in pairs(p) {
                    let r = contrast(fg, bg);
                    if r < 4.5 {
                        low.push(format!("{}: {look}: {what}: {fg:06x} on {bg:06x} is {r:.2}:1", c.label()));
                    }
                }
            }
            let r = contrast(s.card_ink, s.card);
            if r < 4.5 {
                low.push(format!("{}: the name on a Cabinet plate is {r:.2}:1", c.label()));
            }
        }
        assert!(low.is_empty(), "below 4.5:1:\n{}", low.join("\n"));
    }

    /// Settings → Look → Style → Retro's palettes (`retro`, all 16 unified themes), dark and light: every pair above at WCAG AA,
    /// plus the text Retro puts in its windows (the hint bar, the pause menu, notices, quick settings), and the frame's
    /// line and the selection bar at 3:1 against the page (WCAG's non-text contrast).
    #[test]
    fn retro_palettes_are_readable_wcag_aa_in_dark_and_light() {
        let mut low = Vec::new();
        for c in crate::retro::Colours::ALL {
            let s = crate::retro::scheme(c);
            for (look, p) in [("dark", &s.dark), ("light", &s.light)] {
                let mut text = pairs(p);
                text.extend([
                    ("text in a window", p.text, p.pill),
                    ("chalk in a window", p.chalk, p.pill),
                    ("dust in a window", p.dust, p.pill),
                    ("ink on the selection bar", p.ink, p.select),
                    ("chalk on a spine-coloured row", p.chalk, p.spine),
                ]);
                for (what, fg, bg) in text {
                    let r = contrast(fg, bg);
                    if r < 4.5 {
                        low.push(format!("{}: {look}: {what}: {fg:06x} on {bg:06x} is {r:.2}:1", c.label()));
                    }
                }
                let line = crate::retro::frame_line(*p);
                for (what, fg, bg) in [("the frame's line on the page", line, p.void), ("the frame's line on its window", line, p.pill), ("the selection bar on the page", p.select, p.void)] {
                    let r = contrast(fg, bg);
                    if r < 3.0 {
                        low.push(format!("{}: {look}: {what}: {fg:06x} on {bg:06x} is {r:.2}:1 (3:1 needed)", c.label()));
                    }
                }
            }
            let r = contrast(s.card_ink, s.card);
            if r < 4.5 {
                low.push(format!("{}: the name on a Cabinet plate is {r:.2}:1", c.label()));
            }
        }
        assert!(low.is_empty(), "too low:\n{}", low.join("\n"));
    }

    /// Each set is its own: a unique `(scheme, page)` key in each appearance (so Cabinet wood and room light caches
    /// never collide even when Cocoa dark and OLED Black dark share true `#000000`), a dark one that is dark and a light one that
    /// is light, and the selection, frames and accents tinted.
    #[test]
    fn the_colours_differ_and_follow_the_appearance() {
        let mut keys = std::collections::HashSet::new();
        let mut light_pages = std::collections::HashSet::new();
        for c in Colours::ALL {
            let s = c.scheme();
            assert!(light_pages.insert(s.light.void), "{}: a light page colour of its own", c.label());
            set_colours(c);
            set_blend(0);
            assert!(keys.insert(page_key()), "{}: unique dark page_key", c.label());
            set_blend(255);
            assert!(keys.insert(page_key()), "{}: unique light page_key", c.label());
            assert_eq!((s.dark.t, s.light.t), (0, 255), "{}", c.label());
            assert!(luminance(s.dark.void) < 0.02 && luminance(s.light.void) > 0.7, "{}", c.label());
            if c != Colours::Cocoa {
                assert!(s.dark.band != DARK.band && s.dark.chip != DARK.chip && s.light.amber != LIGHT.amber, "{}: tinted", c.label());
                assert!(s.stain > 0, "{}: the wood is stained", c.label());
            }
            let json = serde_json::to_string(&c).unwrap();
            assert_eq!(serde_json::from_str::<Colours>(&json).unwrap(), c, "{json}");
        }
        set_colours(Colours::Cocoa);
        set_blend(0);
        assert_eq!(OLED_BLACK.dark.void, 0x000000, "OLED Black dark background must be true #000000");
        assert_eq!(serde_json::to_string(&Colours::Cocoa).unwrap(), "\"cocoa\"");
        assert_eq!(serde_json::from_str::<Colours>("\"warm\"").unwrap(), Colours::Cocoa, "legacy warm alias");
        assert_eq!(serde_json::to_string(&Colours::Pea).unwrap(), "\"pea\"");
        assert_eq!(serde_json::to_string(&Colours::OledBlack).unwrap(), "\"oled-black\"");
        assert_eq!(serde_json::to_string(&Colours::IndigoCube).unwrap(), "\"indigo-cube\"");
        assert_eq!(Colours::Cocoa.step_on(true, false), Colours::Pea);
        assert_eq!(Colours::Cocoa.step_on(true, true), Colours::Pea);
        assert_eq!(Colours::Pea.step_on(true, false), Colours::OledBlack);
        assert_eq!(Colours::Cocoa.step_on(false, false), Colours::NightExpress);
        // The Mobile view doesn't offer the era sets (it paints no room); Android's handheld view does, as Linux.
        assert_eq!(Colours::Cocoa.step_on(false, true), Colours::Honey);
        assert_eq!(Colours::BlueStation.step_on(true, true), Colours::Rose);
        assert_eq!(Colours::Honey.step_on(true, true), Colours::Cocoa);
        // An era set the handheld view chose, stepped in the Mobile view: on to Cocoa (or back to the last offered).
        assert_eq!(Colours::Eighties.step_on(true, true), Colours::Cocoa);
        assert_eq!(Colours::TwoThousands.step_on(false, true), Colours::Honey);
    }

    #[test]
    fn the_palette_in_use_follows_the_colours_at_once() {
        let h = std::thread::spawn(|| {
            set_blend(255);
            assert_eq!(pal(), LIGHT);
            set_colours(Colours::GreenX);
            assert_eq!(pal(), GREEN_X.light, "the next call mixes the new colours, still light");
            set_blend(0);
            assert_eq!(pal(), GREEN_X.dark);
            assert_eq!(scoped(255, pal), GREEN_X.light);
            assert_eq!(pal(), GREEN_X.dark);
            set_colours(Colours::Cocoa);
            assert_eq!(pal(), DARK);
        });
        h.join().unwrap();
    }

    #[test]
    fn the_palette_starts_dark_and_blends_both_ways() {
        let h = std::thread::spawn(|| {
            assert_eq!(pal(), DARK, "pocket-core and every new thread: dark");
            set_blend(255);
            assert_eq!(pal(), LIGHT);
            set_blend(128);
            let mid = pal();
            assert!(mid.void != DARK.void && mid.void != LIGHT.void);
            assert_eq!(scoped(0, pal), DARK, "an overlay painted dark inside a light screen");
            assert_eq!(pal(), mid, "and the screen's palette is back afterwards");
            assert_eq!(DARK.pick(0x111111, 0xeeeeee), 0x111111);
            assert_eq!(LIGHT.pick(0x111111, 0xeeeeee), 0xeeeeee);
        });
        h.join().unwrap();
    }

    /// The 90s and 2000s era palettes stay clearly distinct in both appearances (including perceptual CIELAB ΔE on the
    /// light walls exceeding the dark pair's) and keep their focused row pill (`select` on `void`) and focus text
    /// (`ink` on `select`) at 4.5:1 or better.
    /// CIELAB ΔE (CIE76) of two colours: how far apart they look.
    fn delta_e(a: u32, b: u32) -> f64 {
        let lab = |c: u32| -> [f64; 3] {
            let lin = |s: u32| {
                let v = ((c >> s) & 0xff) as f64 / 255.0;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            let (r, g, b) = (lin(16), lin(8), lin(0));
            let f = |t: f64| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
            let fx = f((r * 0.4124564 + g * 0.3575761 + b * 0.1804375) / 0.95047);
            let fy = f(r * 0.2126729 + g * 0.7151522 + b * 0.0721750);
            let fz = f((r * 0.0193339 + g * 0.1191920 + b * 0.9503041) / 1.08883);
            [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
        };
        let (la, lb) = (lab(a), lab(b));
        ((la[0] - lb[0]).powi(2) + (la[1] - lb[1]).powi(2) + (la[2] - lb[2]).powi(2)).sqrt()
    }

    /// Every theme looks like itself: what a player sees change when stepping the Theme row (the selection band, the key
    /// chips, the favourites' colour in both appearances and the light page) lies on average at least 15 ΔE from every
    /// other theme's, so no new theme is a near copy of one already there (Rose and Berry, Lagoon and 2000s, Honey and
    /// 80s are the close neighbours).
    #[test]
    fn every_theme_looks_like_itself() {
        let tell = |s: &Scheme| [s.dark.chip, s.dark.band, s.dark.amber, s.light.void, s.light.chip, s.light.band, s.light.amber];
        // Two older pairs sit closer and are told apart otherwise: Pea and Grey Brick by the greens
        // `all_sixteen_themes_are_distinct_and_consistent_across_styles` measures, OLED Black and 80s by the 80s room.
        // They keep their own floor, so neither comes any closer.
        let floor = |a: Colours, b: Colours| match (a, b) {
            (Colours::Pea, Colours::GreyBrick) => 14.0,
            (Colours::OledBlack, Colours::Eighties) => 12.0,
            _ => 15.0,
        };
        let mut close = Vec::new();
        for (i, a) in Colours::ALL.iter().enumerate() {
            for b in &Colours::ALL[i + 1..] {
                let (x, y) = (tell(a.scheme()), tell(b.scheme()));
                let d = x.iter().zip(&y).map(|(p, q)| delta_e(*p, *q)).sum::<f64>() / x.len() as f64;
                if d < floor(*a, *b) {
                    close.push(format!("{} and {}: {d:.1}", a.label(), b.label()));
                }
            }
        }
        assert!(close.is_empty(), "themes too alike (mean ΔE under their floor):\n{}", close.join("\n"));
    }

    #[test]
    fn nineties_and_two_thousands_are_distinct_with_high_contrast_focus() {
        let band_of = |w: &crate::era_room::WallSpec| match w.lower {
            crate::era_room::Lower::Panels { band, .. }
            | crate::era_room::Lower::Window { band, .. }
            | crate::era_room::Lower::Lake { band, .. }
            | crate::era_room::Lower::Grooves { band, .. }
            | crate::era_room::Lower::Tint { band, .. } => band,
        };
        for (name, p) in [
            ("90s dark", &NINETIES.dark),
            ("90s light", &NINETIES.light),
            ("2000s dark", &TWO_THOUSANDS.dark),
            ("2000s light", &TWO_THOUSANDS.light),
        ] {
            let focus = contrast(p.select, p.void);
            let ink = contrast(p.ink, p.select);
            assert!(focus >= 4.5, "{name}: focus pill {:06x} on page {:06x} is {focus:.2}:1 (< 4.5:1)", p.select, p.void);
            assert!(ink >= 4.5, "{name}: ink {:06x} on focus pill {:06x} is {ink:.2}:1 (< 4.5:1)", p.ink, p.select);
        }
        // Clear perceptual separation between 90s (midnight/cool grey) and 2000s (ocean-teal / frosted aqua-sky),
        // with the light pair's ΔE exceeding the dark pair's across page, wall top, and lower band.
        assert!(delta_e(NINETIES.dark.chip, TWO_THOUSANDS.dark.chip) >= 35.0);
        assert!(delta_e(NINETIES.light.select, TWO_THOUSANDS.light.select) >= 20.0);
        assert!(delta_e(NINETIES.light.void, TWO_THOUSANDS.light.void) > delta_e(NINETIES.dark.void, TWO_THOUSANDS.dark.void));
        assert!(delta_e(crate::era_room::NINETIES_LIGHT.top[0], crate::era_room::TWO_THOUSANDS_LIGHT.top[0]) > delta_e(crate::era_room::NINETIES_DARK.top[0], crate::era_room::TWO_THOUSANDS_DARK.top[0]));
        assert!(delta_e(crate::era_room::NINETIES_LIGHT.top[1], crate::era_room::TWO_THOUSANDS_LIGHT.top[1]) > delta_e(crate::era_room::NINETIES_DARK.top[1], crate::era_room::TWO_THOUSANDS_DARK.top[1]));
        assert!(delta_e(band_of(&crate::era_room::NINETIES_LIGHT), band_of(&crate::era_room::TWO_THOUSANDS_LIGHT)) > delta_e(band_of(&crate::era_room::NINETIES_DARK), band_of(&crate::era_room::TWO_THOUSANDS_DARK)));
        assert!(delta_e(NINETIES.light.void, TWO_THOUSANDS.light.void) >= 10.0);
        assert!(delta_e(crate::era_room::NINETIES_LIGHT.top[1], crate::era_room::TWO_THOUSANDS_LIGHT.top[1]) >= 16.0);
    }

    #[test]
    fn the_dark_tokens_are_the_old_constants() {
        assert_eq!((DARK.void, DARK.spine, DARK.label, DARK.ink), (VOID, SPINE, LABEL, INK));
        assert_eq!((DARK.chalk, DARK.dust, DARK.keycap, DARK.alert), (CHALK, DUST, KEYCAP, ALERT));
    }

    /// All 16 unified themes stay distinct across both Barlow and Retro (unique `page_key` across all 64
    /// style/theme/appearance combinations, unique light page colours, dark/light luminance bounds, perceptual
    /// separation of Pea vs Grey Brick and Green X) and preserve the active theme when switching Style.
    #[test]
    fn all_sixteen_themes_are_distinct_and_consistent_across_styles() {
        use crate::font_style::{for_this_thread, FontStyle, RetroLetters};
        let lab = |c: u32| -> [f64; 3] {
            let lin = |s: u32| {
                let v = ((c >> s) & 0xff) as f64 / 255.0;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            let (r, g, b) = (lin(16), lin(8), lin(0));
            let f = |t: f64| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
            let fx = f((r * 0.4124564 + g * 0.3575761 + b * 0.1804375) / 0.95047);
            let fy = f(r * 0.2126729 + g * 0.7151522 + b * 0.0721750);
            let fz = f((r * 0.0193339 + g * 0.1191920 + b * 0.9503041) / 1.08883);
            [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
        };
        let delta_e = |a: u32, b: u32| -> f64 {
            let (la, lb) = (lab(a), lab(b));
            ((la[0] - lb[0]).powi(2) + (la[1] - lb[1]).powi(2) + (la[2] - lb[2]).powi(2)).sqrt()
        };

        let mut all_keys = std::collections::HashSet::new();
        let mut retro_light_pages = std::collections::HashSet::new();

        for c in Colours::ALL {
            let rs = crate::retro::scheme(c);
            assert!(retro_light_pages.insert(rs.light.void), "Retro {}: unique light void", c.label());
            assert_eq!((rs.dark.t, rs.light.t), (0, 255), "Retro {}", c.label());
            assert!(luminance(rs.dark.void) < 0.02 && luminance(rs.light.void) > 0.7, "Retro {}", c.label());

            set_colours(c);
            for (style, letters) in [
                (FontStyle::Barlow, RetroLetters::Departure),
                (FontStyle::Retro, RetroLetters::Departure),
            ] {
                let _s = for_this_thread(style, letters);
                assert_eq!(colours(), c, "switching to {style:?} preserves {c:?}");
                assert_eq!(era_now(), c.era(), "switching to {style:?} preserves era for {c:?}");
                let want = if style == FontStyle::Retro { rs } else { c.scheme() };
                set_blend(0);
                assert_eq!(pal(), want.dark, "{style:?} {c:?} dark palette");
                assert!(all_keys.insert(page_key()), "{style:?} {c:?} dark unique page_key");
                set_blend(255);
                assert_eq!(pal(), want.light, "{style:?} {c:?} light palette");
                assert!(all_keys.insert(page_key()), "{style:?} {c:?} light unique page_key");
            }
            // Retro Pixelify keeps the exact same active theme and Retro scheme too.
            {
                let _s = for_this_thread(FontStyle::Retro, RetroLetters::Pixelify);
                assert_eq!(colours(), c);
                set_blend(0);
                assert_eq!(pal(), rs.dark);
            }
        }
        assert_eq!(all_keys.len(), Colours::ALL.len() * 4, "64 unique style/theme/appearance cache keys");

        // Pea is perceptually distinct from both Grey Brick and Green X in Barlow.
        assert!(delta_e(PEA.light.void, GREY_BRICK.light.void) >= 8.0);
        assert!(delta_e(PEA.light.void, GREEN_X.light.void) >= 12.0);
        assert!(delta_e(PEA.dark.chip, GREY_BRICK.dark.chip) >= 20.0);
        assert!(delta_e(PEA.dark.band, GREEN_X.dark.band) >= 15.0);

        set_colours(Colours::Cocoa);
        set_blend(0);
    }
}
