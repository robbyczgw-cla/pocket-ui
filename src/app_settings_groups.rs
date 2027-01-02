//! Part of the pocket-ui binary: Settings in categories (`SETTINGS_GROUPS` in main.rs). START opens the first category's
//! list straight away (`first_row`), with the categories' symbols in a row at the top, the selected one named, L1 and R1
//! drawn at its ends (`App::paint_settings_header`): L1/R1 go to the previous and next category and round at the ends, a tap on
//! a symbol goes to it. Up on a category's first row puts the focus on the symbols (`SettingsPage::Tabs`): Left/Right
//! switch the category there, Down or A go back into its rows (the tab pattern of console settings). Each list is the old Settings list with only that category's rows (same values, same
//! behaviour); B closes Settings (SETTINGS-IA-DECISION package 2: no page of categories between the shelf and the rows).
//!
//! A category's list is `SettingsPage::List(row)` with `row` an index into the flat `SETTINGS`, as before: every page
//! that comes back with `List(settings_row(NAME))` (its B, a deep link's B) lands in its own category's list, and B
//! from there on the categories. Nothing here reads a file or starts work: the categories have no values, and a
//! category's list works out the values of its own rows only.
//!
//! A row's value (`settings_row_value`): switches show their state, pages a short value ("Home", "Shelf · Dark",
//! "332 games"); a page's row ends in a drawn angle on every row, and the selected row that changes in place adds its
//! ‹ › (`changes_in_place`, `marked`, `kit::row_value`),
//! cut with "…" to the room the name leaves. Look, Add games, Battery, Updates and About come from memory; Wi-Fi's
//! network, Remote access, Time's zone and the paired PCs need a process or a file and come from `settings_values`'
//! thread (`settings_values_refresh`, when a list with one of them is painted, at most every 5 s); until then the row
//! shows its angle alone.

use std::ops::Range;
use std::time::Instant;

use pocket_ui::gfx::Canvas;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use pocket_ui::settings_values::{self as values, page};
use pocket_ui::setup::Only;
use pocket_ui::update;

use super::{App, Opens, SettingsPage, SettingsRow, UserEvent, ADVANCED_ROWS, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD, NU_PILL, NU_SMALL, SETTINGS, SETTINGS_GROUPS};

/// The most lines the selected row's line takes (`kit::footer_text`: the two lowest beside the hints, the rest across the
/// page over them); every row's and category's line fits whole in fewer at Large text in every language
/// (`every_line_fits_at_the_bottom`).
const DESC_LINES: usize = 4;

/// `s` in the lines it takes at the bottom on a screen `w` pixels wide beside hints that start at `hints_at`
/// (`App::paint_desc`, `kit::footer_lines`).
fn desc_lines(text: &mut pocket_ui::text::Text, s: &str, w: i32, hints_at: i32) -> Vec<String> {
    pocket_ui::kit::footer_lines(text, s, w, hints_at, DESC_LINES)
}

/// Whether a row's value needs `settings_values`' thread.
fn needs_facts(opens: Opens) -> bool {
    matches!(opens, Opens::Setup(Only::Wifi | Only::Remote) | Opens::Time | Opens::PcStreaming)
}

/// The categories the first page lists: every entry of `SETTINGS_GROUPS`.
pub(crate) const SHOWN: usize = SETTINGS_GROUPS.len();

/// How many top-level rows the eight categories hold together (before `ADVANCED_ROWS`).
pub(crate) const fn top_count() -> usize {
    let (mut g, mut n) = (0, 0);
    while g < SETTINGS_GROUPS.len() {
        n += SETTINGS_GROUPS[g].1.len();
        g += 1;
    }
    n
}

/// How many rows `SETTINGS` holds together: the eight categories plus `ADVANCED_ROWS`.
pub(crate) const fn count() -> usize {
    top_count() + ADVANCED_ROWS.len()
}

/// Every row of Settings, category after category, followed by `ADVANCED_ROWS`: `SETTINGS`.
pub(crate) const fn flat<const N: usize>() -> [SettingsRow; N] {
    let mut out = [SETTINGS_GROUPS[0].1[0]; N];
    let (mut g, mut k) = (0, 0);
    while g < SETTINGS_GROUPS.len() {
        let rows = SETTINGS_GROUPS[g].1;
        let mut r = 0;
        while r < rows.len() {
            out[k] = rows[r];
            k += 1;
            r += 1;
        }
        g += 1;
    }
    let mut r = 0;
    while r < ADVANCED_ROWS.len() {
        out[k] = ADVANCED_ROWS[r];
        k += 1;
        r += 1;
    }
    out
}

/// Where category `g`'s rows are in `SETTINGS`, shown or not.
pub(crate) fn span(g: usize) -> Range<usize> {
    let start: usize = SETTINGS_GROUPS[..g].iter().map(|c| c.1.len()).sum();
    start..start + SETTINGS_GROUPS[g].1.len()
}

/// Whether row `row` of `SETTINGS` lives in `System › Advanced` rather than a top-level category.
pub(crate) fn is_advanced(row: usize) -> bool {
    row >= top_count()
}

/// Where `ADVANCED_ROWS` sit in `SETTINGS`, shown or not.
pub(crate) fn advanced_span() -> Range<usize> {
    top_count()..SETTINGS.len()
}

/// Whether Settings has a row for `opens`. The LEDs row (the lights around the
/// sticks) is left out on a device without sticks (the H700 handhelds).
#[cfg(not(feature = "brick"))]
pub(crate) fn shown(opens: Opens) -> bool {
    shown_on(opens, pocket_ui::device::current().offers_stick_lights(), false)
}

#[cfg(feature = "brick")]
pub(crate) fn shown(opens: Opens) -> bool {
    shown_on(opens, pocket_ui::device::current().offers_stick_lights(), { #[cfg(feature = "brick")] { pocket_ui::device::brick() } #[cfg(not(feature = "brick"))] { false } })
}

fn shown_on(opens: Opens, sticks: bool, nextui_owned: bool) -> bool {
    // No Bluetooth chip and no stick (the R36S, the RG28XX: `system_ctl::no_bluetooth`): no row that does nothing.
    if matches!(opens, Opens::Bluetooth) && pocket_ui::system_ctl::no_bluetooth() {
        return false;
    }
    if matches!(opens, Opens::Brightness) && !pocket_ui::system_ctl::brightness_available() {
        return false;
    }
    // A TV: no Home app, no Run in background (`tv_mode::TV_HIDES`).
    if pocket_ui::tv_mode::on() && device_key(opens).is_some_and(|k| pocket_ui::tv_mode::TV_HIDES.contains(&k)) {
        return false;
    }
    // Lower screen: only on a handheld with two screens (`second_screen::offered`, the RG DS Plus).
    if matches!(opens, Opens::SecondScreen) && !pocket_ui::second_screen::offered() {
        return false;
    }
    if matches!(opens, Opens::PocketMedia) && !super::app_media::built_in() {
        return false;
    }
    // Add-ons: only on a system one is released for.
    if matches!(opens, Opens::Addons) && !super::app_media::add_on() {
        return false;
    }
    // Last restart: only while there is a code of the last 30 days (`restart_code::shown`, memory only).
    if matches!(opens, Opens::LastRestart) && pocket_ui::restart_code::shown(pocket_ui::recents::now_secs()).is_none() {
        return false;
    }
    // Cartridge mode needs a second card to put the game on (`device::has_second_card_slot`).
    if matches!(opens, Opens::Cartridge) && !pocket_ui::device::current().has_second_card_slot() {
        return false;
    }
    // TV dock mode needs external HDMI or USB-C DisplayPort output on Linux (Android offers it on handhelds, hidden on Android TV via TV_HIDES).
    if matches!(opens, Opens::DockMode) && !pocket_ui::device::android_profile() && !pocket_ui::device::current().offers_dock_mode() {
        return false;
    }
    shown_in(opens, sticks, nextui_owned, pocket_ui::device::android_profile())
}

#[cfg(not(feature = "brick"))]
fn shown_in(opens: Opens, sticks: bool, nextui_owned: bool, android: bool) -> bool {
    !device_key(opens).is_some_and(|k| pocket_ui::device::hides_in(k, sticks, nextui_owned, android))
}

#[cfg(feature = "brick")]
fn shown_in(opens: Opens, sticks: bool, nextui_owned: bool, android: bool) -> bool {
    let kept = { #[cfg(feature = "brick")] { brick_keeps(opens) } #[cfg(not(feature = "brick"))] { false } };
    (kept || brick_has(opens) || !device_key(opens).is_some_and(|k| pocket_ui::device::hides_in(k, sticks, nextui_owned, android)))
        && { #[cfg(feature = "brick")] { !brick_hides(opens) } #[cfg(not(feature = "brick"))] { true } }
}

/// The Brick has its own motor and lights (`brick_hw`): Haptics and LEDs stay on its Settings although it has no sticks and is not a
/// handheld the way ROCKNIX's are.
#[cfg(feature = "brick")]
fn brick_has(opens: Opens) -> bool {
    #[cfg(feature = "brick")]
    {
        pocket_ui::device::brick() && (matches!(opens, Opens::Haptics | Opens::GameRumble) || matches!(opens, Opens::Leds) && pocket_ui::brick_profile::lights_page())
    }
    #[cfg(not(feature = "brick"))]
    {
        let _ = opens;
        false
    }
}

/// Settings → System → Home app: pocket-ui is Android's Home app now (read when this view comes to the front,
/// `app_android::refresh_home_app`). Linux shows no such row.
fn home_app_held() -> bool {
    #[cfg(all(target_os = "android", feature = "handheld"))]
    return crate::app_android::home_app_held();
    #[cfg(not(all(target_os = "android", feature = "handheld")))]
    false
}

/// Settings → System → Run in background: pocket-ui is off Android's battery optimisation (read when this view has the
/// focus, `app_android::battery_exempt`). Linux shows no such row.
fn battery_exempt() -> bool {
    #[cfg(all(target_os = "android", feature = "handheld"))]
    return crate::app_android::battery_exempt();
    #[cfg(not(all(target_os = "android", feature = "handheld")))]
    false
}

/// The pages a device may lack (`pocket_ui::device::hides`, also behind the Tour cards): the lights around the sticks;
/// power button.
fn device_key(opens: Opens) -> Option<&'static str> {
    Some(match opens {
        Opens::Leds => "leds",
        Opens::Haptics => "haptics",
        // Where nothing can vibrate (a dArkOS handheld without a motor), Game rumble goes with Haptics; Android keeps it
        // (`device::hides_in`).
        Opens::GameRumble => "game_rumble",
        Opens::Sync => "sync",
        Opens::Pockets => "pocket_sync",
        Opens::Tailscale => "tailscale",
        Opens::Tools => "tools",
        Opens::PerfFan => "perf_fan",
        Opens::Setup(Only::Wifi) => "radios",
        // Radios too (`device::hides_in`), but the dArkOS port leaves these two out and keeps the Wi-Fi row.
        Opens::Bluetooth => "bluetooth",
        Opens::Setup(Only::Remote) => "remote",
        // Need the GPU path or a writable games folder: not in the dArkOS port (`darkos::NEEDS_GPU`, `LEAVES_OUT`).
        Opens::Frames => "frames",
        Opens::Romm => "romm",
        Opens::Time => "time",
        // Android follows its own 12/24-hour setting (`phone_corner`): no row there (`device::ANDROID_HIDES`).
        Opens::Clock => "clock_format",
        Opens::Kids => "kids",
        // Not on Android (`device::ANDROID_HIDES`).
        Opens::OnStart => "on_start",
        Opens::Controllers => "controllers",
        Opens::Updates => "updates",
        // What only a Linux handheld has (`device::ANDROID_HIDES`).
        Opens::SleepPower => "sleep",
        Opens::Storage => "storage",
        Opens::HiddenGames => "android_hidden_games",
        Opens::Web => "web",
        Opens::PcStreaming => "pc_streaming",
        Opens::NightLight => "night_light",
        Opens::DockMode => "dock_mode",
        Opens::ScreenColour => "screen_colour",
        Opens::Battery => "battery",
        Opens::HomeApp => "android_home",
        Opens::Background => "android_background",
        Opens::BackToEs => "darkos_es",
        Opens::Gamelist => "gamelist",
        Opens::ImportSaves => "import_saves",
        Opens::CardImport => "card_import",
        Opens::Migrate => "migrate",
        Opens::Backup => "backup",
        Opens::TestButtons => "test_buttons",
        Opens::Report => "report",
        Opens::ZoomInPause => "zoom_pause",
        Opens::BootScreen => "boot_screen",
        // Only with a second card slot (`shown_on`); not on Android, not in the dArkOS port (`pocket_ui::cartridge`).
        Opens::Cartridge => "cartridge",
        // Two screens only (`shown_on`); Android owns both panels there.
        Opens::SecondScreen => "lower_screen",
        // Android only, with a built-in lower panel and Lower screen on (`device::hides_in`).
        Opens::LowerPlay => "lower_play",
        Opens::OverGame => "over_game",
        Opens::RememberQuit => "quit_without_saving",
        Opens::Screenshots => "screenshots",
        // Android's alone: its apps on a shelf (`device::hides_in`).
        Opens::AndroidGames => "android_games",
        Opens::AndroidExtras => "android_extras",
        Opens::SaveBackup => "android_saves",
        Opens::MediaPlace => "android_media",
        // Also only where the system has a player for it (`shown_on`).
        Opens::PocketMedia => "android_pocket_media",
        // Also only where an add-on is released (`shown_on`). On Android Pocket Media is built in.
        Opens::Addons => "addons",
        Opens::Licences => "android_licences",
        _ => return None,
    })
}

/// The rows of category `g` that are shown, as indexes into `SETTINGS`, in their order. Painting, moving, touch and
/// the hint bar all count in this list, so a row that is not there leaves no gap and no dead tap.
pub(crate) fn rows(g: usize) -> Vec<usize> {
    span(g).filter(|i| shown(SETTINGS[*i].1)).collect()
}

/// The rows of `System › Advanced` that are shown on this device, as indexes into `SETTINGS`, in their order.
pub(crate) fn advanced_rows() -> Vec<usize> {
    advanced_span().filter(|i| shown(SETTINGS[*i].1)).collect()
}

#[cfg(test)]
fn rows_in(g: usize, sticks: bool, nextui_owned: bool, android: bool) -> Vec<usize> {
    span(g).filter(|i| shown_in(SETTINGS[*i].1, sticks, nextui_owned, android)).collect()
}

#[cfg(test)]
fn advanced_rows_in(sticks: bool, nextui_owned: bool, android: bool) -> Vec<usize> {
    advanced_span().filter(|i| shown_in(SETTINGS[*i].1, sticks, nextui_owned, android)).collect()
}

/// The name of row `i` of `SETTINGS` as this device paints it: its own, except the Brick's lights row, which carries its page's title
/// (`app_brick_lights::TITLE`, "Lights & buttons") instead of the sticks' "LEDs". The table keeps "LEDs" (the handhelds, the manual's
/// tables, `settings_row`); everything that shows a row's name asks here.
pub(crate) fn row_name(i: usize) -> &'static str {
    #[cfg(feature = "brick")]
    if pocket_ui::device::brick() && matches!(SETTINGS[i].1, Opens::Leds) {
        return super::app_brick_lights::TITLE;
    }
    // No fan: the row is called as its page, "Performance" (`perf_fan_page::title`).
    if matches!(SETTINGS[i].1, Opens::PerfFan) {
        return pocket_ui::perf_fan_page::title();
    }
    SETTINGS[i].0
}

/// The row that opens the lights page, to come back to from it.
#[cfg(feature = "brick")]
pub(crate) fn leds_row() -> usize {
    SETTINGS.iter().position(|s| matches!(s.1, Opens::Leds)).unwrap_or(0)
}

/// no PortMaster).
pub(crate) fn row_line(i: usize) -> &'static str {
    row_line_in(i, pocket_ui::device::android_profile())
}

/// [`row_line`] with Android's profile given. Android's setup has no Wi-Fi step, its About has no network, its Add games has no file
/// sharing and PortMaster is a Linux program, so those lines say what is there.
pub(crate) fn row_line_in(i: usize, android: bool) -> &'static str {
    if android {
        match SETTINGS[i].1 {
            Opens::FirstStart => return "Re-run setup for language, games and look. Your games and saves stay safe.",
            Opens::About => return "Version, games, free space and battery.",
            Opens::Setup(Only::Games) => return "Where each system's games and BIOS files go.",
            Opens::Setup(Only::Extras) => return "Box art, cheats and starter pack.",
            // Android's quick settings have no Rumble row (Quick settings stay small).
            Opens::GameRumble => return "Off: no game rumbles, even if its own Rumble is on.",
            // Android's player has no HOME + A: its Screenshot is in the pause menu's Options (device test 29.11.2026).
            Opens::Screenshots => return "Screenshots from the pause menu (Options › Screenshot), newest first.",
            // Android's Advanced list has no hardware tools or Linux overlays; Android TV also hides Run in background.
            Opens::Advanced if pocket_ui::tv_mode::on() => return ADVANCED_ANDROID_TV_LINE,
            Opens::Advanced => return ADVANCED_ANDROID_LINE,
            _ => {}
        }
    }
    // NextUI owns overlays and hardware controls itself, so its Advanced list holds screen colour, controllers, boot screens, shelf space and RomM.
    #[cfg(feature = "brick")]
    if matches!(SETTINGS[i].1, Opens::Advanced) && pocket_ui::device::brick() && !pocket_ui::brick_profile::standalone() {
        return ADVANCED_NEXTUI_LINE;
    }
    // No fan of ours (`device::no_fan`): the row is Performance, its line names only the processor .
    if matches!(SETTINGS[i].1, Opens::PerfFan) && pocket_ui::device::no_fan() {
        return "Processor speed, in games and in menus.";
    }
    // Controller setup names where controllers are paired, only where that row is (Android pairs in its own settings, NextUI's
    // Brick card has no Bluetooth row).
    if matches!(SETTINGS[i].1, Opens::Controllers) && (android || !shown(Opens::Bluetooth)) {
        return CONTROLLERS_LINE_UNPAIRED;
    }
    if matches!(SETTINGS[i].1, Opens::Web) {
        return pocket_ui::web_page::companion_description();
    }
    // The dArkOS port: Wi-Fi is dArkOS's, its page shows the connection (`setup::DARKOS_WIFI`).
    if matches!(SETTINGS[i].1, Opens::Setup(Only::Wifi)) && pocket_ui::device::darkos_port() {
        return "Set up in dArkOS. Shows whether it is connected.";
    }
    // ConnMan without NetworkManager (AURKNIX): the same, set up in its EmulationStation (`setup::SYSTEM_WIFI`).
    if matches!(SETTINGS[i].1, Opens::Setup(Only::Wifi)) && pocket_ui::wifi::connman_only() {
        return "Set up in EmulationStation. Shows whether it is connected.";
    }
    // A handheld without Wi-Fi of ours (`device::no_own_wifi`, also the dArkOS port): its first start has no Wi-Fi step.
    if matches!(SETTINGS[i].1, Opens::FirstStart) && pocket_ui::device::no_own_wifi() {
        return "Re-run setup for language, games and look. Your games and saves stay safe.";
    }
    // No file sharing here (no Wi-Fi of ours, or a card without an SMB server): Add games has none to name.
    if matches!(SETTINGS[i].1, Opens::Setup(Only::Games)) && !pocket_ui::wifi::has_file_sharing() {
        return "Where each system's games and BIOS files go.";
    }
    // No PortMaster here (`ports::offered`): the row names what is left.
    #[cfg(feature = "brick")]
    if matches!(SETTINGS[i].1, Opens::Setup(Only::Extras)) && !pocket_ui::ports::offered() {
        return "Box art and game pictures.";
    }
    #[cfg(feature = "brick")]
    if pocket_ui::device::brick() {
        match SETTINGS[i].1 {
            Opens::Leds => return "The Brick's lights, the F1 and F2 keys and the FN switch.",
            Opens::Haptics => return "Light tactile clicks as you browse, and their strength. Game rumble is the next row.",
            // Nothing on the card updates TrimUI's system: "and the system" promised what the page can't do.
            Opens::Updates => return "New versions of pocket-ui.",
            Opens::PerfFan => return "CPU speed limits for games and menus.",
            Opens::Setup(Only::Extras) => return "Box art, PortMaster games, cheats.",
            _ => {}
        }
    }
    SETTINGS[i].2
}

/// The categories with at least one row on this device, in their order: a category whose rows are all hidden (Connections
/// in Android's handheld view, `device::ANDROID_HIDES`) is not there.
pub(crate) fn shown_groups() -> Vec<usize> {
    (0..SHOWN).filter(|g| !rows(*g).is_empty()).collect()
}

/// The category START opens on: Look on every platform (already Android's start since 19.11.2026;
/// everyday look and feel first instead of Connections).
pub(crate) fn first_group() -> usize {
    start_group(&shown_groups())
}

/// [`first_group`] among the categories `shown`.
fn start_group(shown: &[usize]) -> usize {
    shown
        .iter()
        .copied()
        .find(|g| SETTINGS_GROUPS[*g].0.trim_end_matches('\u{200b}') == "Look")
        .or_else(|| shown.first().copied())
        .unwrap_or(0)
}

/// What START opens: the first category's first row.
pub(crate) fn first_row() -> usize {
    rows(first_group()).first().copied().unwrap_or(0)
}

/// The category `steps` along the shown ones from `g` (negative: back), round at the ends: L1/R1 and a tap on a symbol.
fn group_after(shown: &[usize], g: usize, steps: i32) -> usize {
    let n = shown.len().max(1) as i32;
    let at = shown.iter().position(|s| *s == g).unwrap_or(0) as i32;
    shown.get((at + steps).rem_euclid(n) as usize).copied().unwrap_or(g)
}

#[cfg(test)]
fn shown_groups_in(sticks: bool, nextui_owned: bool, android: bool) -> Vec<usize> {
    (0..SHOWN).filter(|g| !rows_in(*g, sticks, nextui_owned, android).is_empty()).collect()
}

#[cfg(test)]
fn first_group_in(android: bool) -> usize {
    let shown = shown_groups_in(true, false, android);
    start_group(&shown)
}

/// Up and Down inside `System › Advanced` (wrapping at the ends).
pub(crate) fn advanced_input(row: usize, b: Button) -> Option<SettingsPage> {
    let r = advanced_rows();
    if r.is_empty() {
        return Some(SettingsPage::Advanced(row));
    }
    let (at, len) = (r.iter().position(|i| *i == row).unwrap_or(0), r.len());
    let at = match b {
        Button::Up => (at + len - 1) % len,
        Button::Down => (at + 1) % len,
        _ => at,
    };
    Some(SettingsPage::Advanced(r[at]))
}

/// The category row `row` of `SETTINGS` is in.
pub(crate) fn group_of(row: usize) -> usize {
    (0..SETTINGS_GROUPS.len()).find(|g| span(*g).contains(&row)).unwrap_or(0)
}

/// Up, Down, L1, R1 and B in a category's list (A there is the row's own business, `App::settings_input`). `None` closes
/// Settings: B goes back to the shelf at once, there is no page of categories in between.
pub(crate) fn groups_input(page: SettingsPage, b: Button) -> Option<SettingsPage> {
    match (page, b) {
        // Up on the first row: the focus goes to the categories at the top (the tab pattern of console settings).
        (SettingsPage::List(row), Button::Up) if rows(group_of(row)).first() == Some(&row) => Some(SettingsPage::Tabs(row)),
        // Moving stays in the category; Down on the last row goes round to the first, as the long list did.
        (SettingsPage::List(row), Button::Up | Button::Down) => {
            let r = rows(group_of(row));
            let (at, len) = (r.iter().position(|i| *i == row).unwrap_or(0), r.len());
            let at = if b == Button::Up { (at + len - 1) % len } else { (at + 1) % len };
            Some(SettingsPage::List(r[at]))
        }
        // On the categories: Left/Right and L1/R1 go to the previous/next one at once, round at the ends; Down or A into
        // its rows, on the first; B out of Settings; nothing else moves.
        (SettingsPage::Tabs(row), Button::Left | Button::Right | Button::L1 | Button::R1) => {
            let g = group_after(&shown_groups(), group_of(row), if matches!(b, Button::Right | Button::R1) { 1 } else { -1 });
            Some(rows(g).first().map_or(page, |r| SettingsPage::Tabs(*r)))
        }
        (SettingsPage::Tabs(row), Button::Down) => Some(SettingsPage::List(row)),
        (SettingsPage::Tabs(row), b) if b == CONFIRM => Some(SettingsPage::List(row)),
        (SettingsPage::Tabs(_), b) if b == CANCEL => None,
        // The previous or next category with a row here, at its first row; round at the ends.
        (SettingsPage::List(row), Button::L1 | Button::R1) => {
            let g = group_after(&shown_groups(), group_of(row), if b == Button::R1 { 1 } else { -1 });
            Some(rows(g).first().map_or(page, |r| SettingsPage::List(*r)))
        }
        (SettingsPage::List(_), b) if b == CANCEL => None,
        (page, _) => Some(page),
    }
}

/// Where Settings' switches without a page of their own stand (Look → Appearance, Theme, Style, Motion; Controls &
/// sound → Buttons' two): part of `App::feedback_view`, so that switching one clicks as any other change does.
/// Each process-wide choice is read where it lives; the App's own two are handed in.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Switches {
    appearance: pocket_ui::settings::Appearance,
    layout: pocket_ui::button_layout::ButtonLayout,
    motion: pocket_ui::motion::Motion,
    colours: pocket_ui::palette::Colours,
    theme_gen: u32,
    font: pocket_ui::font_style::FontStyle,
    letters: pocket_ui::font_style::RetroLetters,
    prompts: pocket_ui::button_prompts::PromptStyle,
}

impl Switches {
    pub(crate) fn now(appearance: pocket_ui::settings::Appearance, layout: pocket_ui::button_layout::ButtonLayout) -> Switches {
        Switches {
            appearance,
            layout,
            motion: pocket_ui::motion::level(),
            colours: pocket_ui::palette::colours(),
            theme_gen: pocket_ui::palette::theme_gen(),
            font: pocket_ui::font_style::get(),
            letters: pocket_ui::font_style::retro_letters(),
            prompts: pocket_ui::button_prompts::get(),
        }
    }
}

/// The Theme row's value: shared across Barlow and Retro (custom theme name when active, else built-in label).
fn colours_label() -> String {
    pocket_ui::palette::active_theme_label()
}

/// The icon of each category of `SETTINGS_GROUPS` in the Retro style (`retro`), in its order: colour pictures.
/// Controls has the controller, Screen & sound the loudspeaker, Playing the play button (Settings v2).
const RETRO_ICONS: [pocket_ui::retro::Icon; SETTINGS_GROUPS.len()] = {
    use pocket_ui::retro::Icon;
    [Icon::Connections, Icon::Look, Icon::Sound, Icon::Playing, Icon::Continue, Icon::Games, Icon::System, Icon::Help]
};

/// The same in the other styles (the length keeps one each).
const ICONS: [pocket_ui::ui_art::Icon; SETTINGS_GROUPS.len()] = {
    use pocket_ui::ui_art::Icon;
    [Icon::Connections, Icon::Look, Icon::Sound, Icon::Playing, Icon::Play, Icon::Games, Icon::System, Icon::Help]
};

/// Whether a row changes its value in place rather than opening a page: Left/Right step it (A changes it too, as it
/// always did), the selected one shows its value in ‹ ›, and it never ends in a page's angle (Settings 0.5.1: which rows
/// open a page and which change in place was not clear enough, and Zoom in the pause menu took only A; a hand walk).
/// One list for the hints, the marks and the keys, so a new row can't take A alone (tests/user_journeys.rs walks them).
pub(crate) fn changes_in_place(opens: Opens) -> bool {
    matches!(
        opens,
        Opens::Appearance | Opens::Colours | Opens::Font | Opens::TextSize | Opens::Motion | Opens::Animations
            | Opens::Brightness | Opens::Volume | Opens::ScreenColour | Opens::Sounds | Opens::Extra(_)
            | Opens::Haptics | Opens::GameRumble | Opens::OnStart | Opens::Cartridge | Opens::SecondScreen | Opens::LowerPlay | Opens::MonoAudio | Opens::Clock | Opens::HeadphonePause | Opens::RememberQuit | Opens::BootScreen | Opens::MomentPhotos | Opens::RemindWhere
            | Opens::Frames | Opens::OverGame | Opens::ZoomInPause | Opens::Seasons | Opens::ShelfSpace | Opens::Language
    )
}

/// Row `opens`'s value `value` with its marks as painted (`kit::row_value`): a page's row ends in its angle on every row
/// (">" alone without a value), a row that changes in place shows ‹ › on the selected row only and no angle.
fn marked(opens: Opens, value: String, selected: bool) -> String {
    let bare = value.strip_prefix("‹ ").and_then(|v| v.strip_suffix(" ›")).map_or(value.clone(), str::to_string);
    if changes_in_place(opens) {
        let bare = bare.strip_suffix(" >").unwrap_or(&bare).to_string();
        if selected { format!("‹ {bare} ›") } else { bare }
    } else if bare == ">" || bare.ends_with(" >") {
        bare
    } else {
        values::page(&bare)
    }
}

/// Whether the value of row `i` is a name, painted as it is: a Wi-Fi named "Off" or "Unknown" must not be translated (the
/// Wi-Fi page shows it as it is), nor a font, a layout, a language or a city.
pub(crate) fn value_is_typed(i: usize) -> bool {
    typed_value(SETTINGS[i].1, &values::get().wifi)
}

fn typed_value(opens: Opens, wifi: &Option<values::Wifi>) -> bool {
    // Rows whose value is a name in every language: the style's font ("Barlow"), the buttons' layouts ("Nintendo"), the
    // language in its own name ("Deutsch"), a user-authored custom theme name, and the time zone's city (already in
    // the language, `timezone::city_here`).
    matches!(opens, Opens::Font | Opens::Buttons | Opens::Language | Opens::Time)
        || (matches!(opens, Opens::Colours) && pocket_ui::palette::has_custom_theme())
        || matches!(opens, Opens::Setup(Only::Wifi)) && matches!(wifi, Some(values::Wifi::Connected(Some(_))))
}

/// Controller setup's line where Settings has no Bluetooth row to pair in.
const CONTROLLERS_LINE_UNPAIRED: &str = "A separate layout for each controller, in menus and games.";

/// System → Advanced's footer line on Android handhelds (no Linux overlays or hardware tools).
const ADVANCED_ANDROID_LINE: &str = "Console boot screens and background running.";
/// System → Advanced's footer line on Android TV (also hides Run in background).
const ADVANCED_ANDROID_TV_LINE: &str = "Console boot screens.";
/// System → Advanced's footer line on NextUI (NextUI owns overlays and hardware tools itself).
#[cfg(any(feature = "brick", test))]
const ADVANCED_NEXTUI_LINE: &str = "Screen colour, boot screens and zoom in the pause menu.";

/// Settings → Screen & sound → Lower screen's value (two screens only).
fn second_screen_value(mode: pocket_ui::second_screen::LowerMode) -> &'static str {
    mode.label()
}

/// Motion's display key: `"Full\u{200b}"` keeps Motion separate from the battery's `"Full"` (so Korean and Chinese
/// translate Motion as 전체/完整 instead of battery-full 완충/已充满).
fn motion_label(m: pocket_ui::motion::Motion) -> &'static str {
    match m {
        pocket_ui::motion::Motion::Full => "Full\u{200b}",
        other => other.name(),
    }
}

/// The line under Remind me where I was while it is Off.
const REMIND_OFF_LINE: &str = "No reminder after a long break.";

/// The line under Console boot screen while it is On: which starts, which consoles, and what it needs.
/// Photos of big moments switched on: what happens now (Off, the row says what it would do).
const PHOTOS_ON_LINE: &str = "On: snapshots save quietly and slip into the case when you quit (press Down on the box).";
/// Photos of big moments' third value (where pocket-core draws the game) and its line.
const PHOTOS_IN_PLAY: &str = "Also in play";
const PHOTOS_IN_PLAY_LINE: &str = "Also live: soft flash and edge slide-out during play, then tucked into the case.";
const BOOT_ON_LINE: &str = "Plays classic console boot logos on GB, GBA, PS1, Dreamcast, Saturn, Mega-CD and PC Engine CD on fresh launches. Needs BIOS in roms/bios.";
/// The line under Cartridge mode while it is On: the two ways to the shelf.
const CARTRIDGE_ON_LINE: &str = "For the shelf, hold any button while it starts, or pick Shelf in the game's HOME menu.";

/// The line under Continue where I quit while it is Off.
/// Settings › Controls › Buttons on Android (`settings_row_desc`): its page has no Button layout.
pub(crate) const BUTTONS_ANDROID_LINE: &str = "How the buttons look in the hints, and where A sits in games.";
const REMEMBER_OFF_LINE: &str = "Quit won't auto-save: next launch starts fresh, keeping older states under Load.";

impl App {
    /// Photos of big moments' value: Off, On, or Also in play (settings.json's `moment_in_play`, where the device has it).
    pub(crate) fn moment_photos_value(&self) -> &'static str {
        match (self.moment_photos, self.moment_in_play && !pocket_ui::device::hides("moment_in_play", false, false)) {
            (false, _) => values::on_off(false),
            (true, false) => values::on_off(true),
            (true, true) => PHOTOS_IN_PLAY,
        }
    }

    /// The value at the right of `SETTINGS[i]` (`sel`: the selected row, whose switches show ‹ ›), at most `room`
    /// pixels wide. Nothing here reads a file or starts a process.
    pub(crate) fn settings_row_value(&mut self, i: usize, sel: usize, room: i32) -> String {
        let facts = values::get();
        let value = match SETTINGS[i].1 {
            #[cfg(feature = "brick")]
            Opens::Haptics if pocket_ui::device::brick() => self.brick_haptics_value(i == sel),
            Opens::Haptics => values::on_off(pocket_ui::rumble::menu_haptics()).to_string(),
            Opens::GameRumble => values::on_off(pocket_ui::rumble::games_rumble()).to_string(),
            Opens::Extra(e) if i == sel => format!("‹ {} ›", values::on_off(pocket_ui::cozy_extras::on(e))),
            Opens::Extra(e) => values::on_off(pocket_ui::cozy_extras::on(e)).to_string(),
            Opens::OnStart if i == sel => format!("‹ {} ›", self.on_start.label()),
            Opens::OnStart => self.on_start.label().to_string(),
            Opens::RememberQuit => values::on_off(self.remember_quit).to_string(),
            Opens::SecondScreen => second_screen_value(self.second_screen_mode()).to_string(),
            Opens::LowerPlay => self.lower_play.label().to_string(),
            Opens::MonoAudio => values::on_off(self.mono_audio).to_string(),
            Opens::PocketMedia => page(values::on_off(self.media.settings.on)),
            Opens::Clock => pocket_ui::status_corner::clock_format().label().to_string(),
            Opens::HeadphonePause => values::on_off(self.headphone_pause).to_string(),
            Opens::RemindWhere => values::on_off(self.remind_where).to_string(),
            Opens::ZoomInPause => values::on_off(self.zoom_in_pause).to_string(),
            Opens::Seasons if i == sel => format!("‹ {} ›", self.seasons.label()),
            Opens::Seasons => self.seasons.label().to_string(),
            Opens::ShelfSpace if i == sel => format!("‹ {} ›", self.shelf_space_value()),
            Opens::ShelfSpace => self.shelf_space_value(),
            Opens::BootScreen => values::on_off(self.boot_screen).to_string(),
            Opens::Cartridge => values::on_off(self.cartridge).to_string(),
            Opens::MomentPhotos => self.moment_photos_value().to_string(),
            Opens::Animations if i == sel => format!("‹ {} ›", self.animations_in_use().name()),
            Opens::Animations => self.animations_in_use().name().to_string(),
            Opens::Buttons => page(&self.buttons_list_value()),
            Opens::Frames if i == sel => format!("‹ {} ›", self.frames.label()),
            Opens::Frames => self.frames.label().to_string(),
            Opens::OverGame if i == sel => format!("‹ {} ›", self.over_game.label()),
            Opens::OverGame => self.over_game.label().to_string(),
            // In its own name, never translated (`i18n::Cache::get`).
            Opens::Language if i == sel => format!("‹ {} ›", pocket_ui::i18n::current().name()),
            Opens::Language => pocket_ui::i18n::current().name().to_string(),
            Opens::TextSize if i == sel => format!("‹ {} ›", pocket_ui::type_scale::get().label()),
            Opens::TextSize => pocket_ui::type_scale::get().label().to_string(),
            // The quick settings' levels, from memory (`Sys::level_label`); a look in the background keeps them fresh.
            Opens::Brightness | Opens::Volume => {
                let now = Instant::now();
                self.sys.watch_levels(now);
                let row = if matches!(SETTINGS[i].1, Opens::Brightness) { pocket_ui::quick::Row::Brightness } else { pocket_ui::quick::Row::Volume };
                let level = self.sys.level_label(row, now);
                if i == sel { format!("‹ {level} ›") } else { level }
            }
            Opens::ScreenColour if i == sel => format!("‹ {} ›", self.sys.look().warmth_label()),
            Opens::ScreenColour => self.sys.look().warmth_label(),
            Opens::Tour => self.tour_list_value(),
            Opens::HomeApp => values::on_off(home_app_held()).to_string(),
            Opens::Background => values::on_off(battery_exempt()).to_string(),
            Opens::Sounds if i == sel && self.sound.on => format!("‹ {} ›", self.sound.label()),
            Opens::Sounds => self.sound.label(),
            // Only ">" until its state was read (`startup::Later`), as for the pages below that say it themselves.
            Opens::Sync => self.sync.shown().map_or_else(|| ">".into(), |s| page(values::on_off(s.prefs.enabled))),
            Opens::Pockets => page(&self.pocket_sync_list_value()),
            // The free space of the last look (at start, after each game): memory only (`app_storage`).
            Opens::Storage | Opens::HiddenGames => self.storage_list_value(),
            // How many favorites wait to be added: memory only (`app_gamelist`).
            Opens::Gamelist => self.gamelist_list_value(),
            // How many screenshots there are: memory only (`app_gallery`).
            Opens::Screenshots => self.gallery_list_value(),
            // How many apps stand on Ports & apps: memory only (`app_android_games`).
            Opens::AndroidGames => self.android_games_list_value(),
            // How many consoles play with another emulator than their default: the cache only (`app_emulators`).
            Opens::Emulators => self.emulators_list_value(),
            // The level as Android said it last (`app_android_extras`); only ">" before the page was opened.
            Opens::AndroidExtras => self.android_extras_list_value(),
            #[cfg(feature = "brick")]
            Opens::Leds if pocket_ui::device::brick() => page(super::app_brick_lights::list_value(&self.leds)),
            Opens::Leds => page(self.leds.summary()),
            Opens::NightLight => page(&self.night.summary()),
            Opens::DockMode => page(&self.dock_list_value()),
            Opens::Tailscale => self.tailscale_list_value(),
            Opens::Romm => self.romm_list_value(),
            Opens::Web => self.web_list_value(),
            Opens::Bluetooth => self.bluetooth_list_value(),
            Opens::Curator => self.curator_list_value(),
            Opens::Achievements => self.achievements_list_value(),
            Opens::SleepPower => page(&self.sleep_power_value()),
            Opens::PerfFan => page(&values::perf_fan(self.perf_prefs().games_performance, self.perf_prefs().games_fan)),
            Opens::Setup(Only::Look) => page(self.theme.name()),
            Opens::Setup(Only::Play) => pocket_ui::features::Profile::of(&self.switches()).name().to_string(),
            Opens::Colours if i == sel => format!("‹ {} ›", colours_label()),
            Opens::Colours => colours_label().to_string(),
            Opens::Font if i == sel => format!("‹ {} ›", pocket_ui::font_style::row_label()),
            Opens::Font => pocket_ui::font_style::row_label().to_string(),
            Opens::Appearance if i == sel => format!("‹ {} ›", self.appearance.name()),
            Opens::Appearance => self.appearance.name().to_string(),
            Opens::Motion if i == sel => format!("‹ {} ›", motion_label(pocket_ui::motion::level())),
            Opens::Motion => motion_label(pocket_ui::motion::level()).to_string(),
            Opens::Setup(Only::Games) => page(&values::games(self.systems.iter().map(|s| s.games.len()).sum())),
            Opens::GameCheck => page(&self.game_check_value()),
            Opens::ImportSaves => page(&self.card_save_import_list_value()),
            Opens::Migrate => page(""),
            // The code itself (`restart_code`, memory only); the row is there only with one.
            Opens::LastRestart => pocket_ui::restart_code::shown(pocket_ui::recents::now_secs()).map(|r| r.code()).unwrap_or_default(),
            // Hidden systems that have games: the row says so, since Home shows nothing of them; otherwise note Favourites first when on.
            Opens::ShelfSystems => {
                let hidden = self.systems.iter().filter(|s| !s.games.is_empty() && self.hidden.contains(&s.name)).count();
                if hidden > 0 {
                    page(&values::hidden_systems(hidden))
                } else if self.favourites_first {
                    page("Favourites first")
                } else {
                    page("")
                }
            }
            Opens::Setup(Only::Wifi) => page(&facts.wifi.map(|w| w.label()).unwrap_or_default()),
            Opens::Setup(Only::Remote) => page(facts.ssh.map(values::on_off).unwrap_or_default()),
            Opens::Time => page(&facts.zone.as_deref().map(values::zone).unwrap_or_default()),
            Opens::PcStreaming => page(&facts.pcs.map(values::pcs).unwrap_or_default()),
            // The figure alone: "charging" is in the pill above.
            Opens::Battery => page(&pocket_ui::status_corner::status().battery.map(|b| format!("{}%", b.percent)).unwrap_or_default()),
            Opens::Updates => {
                let newer = self.updates.app_available().map(|a| a.version.as_str());
                #[cfg(not(feature = "brick"))]
                let shown = values::updates(update::shown_version(), newer);
                #[cfg(feature = "brick")]
                let shown = values::updates(&update::brick_short(update::app_version()), newer.map(update::brick_short).as_deref());
                page(&shown)
            }
            #[cfg(not(feature = "brick"))]
            Opens::About => page(update::shown_version()),
            #[cfg(feature = "brick")]
            Opens::About => page(&update::brick_short(update::app_version())),
            _ => ">".to_string(),
        };
        let max_w = values::max_w(room);
        let shown = marked(SETTINGS[i].1, value, i == sel);
        let lang = pocket_ui::i18n::current();
        // The words only are looked up and drawn (`kit::row_value`): "Shelf >" and "‹ Home ›" are no lines of the table, and asking
        // for them ran every pattern of it. A value the code can say in the language ("Auto · Quiet") is said and kept as it is.
        let shown = match values::translated_in_code(lang, values::split_decoration(&shown).1) {
            Some(words) => {
                self.text.keep_as_is(&words);
                let (pre, _, post) = values::split_decoration(&shown);
                format!("{pre}{words}{post}")
            }
            None => shown,
        };
        let text = &mut self.text;
        values::fit_translated(&shown, max_w, |v| pocket_ui::i18n::tr_in(lang, v), |s| {
            let (pre, words, post) = values::split_decoration(s);
            text.width(Face::Body, 36, pre) + text.width(Face::Body, 36, words) + text.width(Face::Body, 36, post)
        })
    }

    /// The line under row `i` of `SETTINGS` as it is now: a cozy extra's note while another switch keeps it from
    /// showing (`App::extra_row_line`), else its own (`row_line`).
    pub(crate) fn settings_row_desc(&self, i: usize) -> &'static str {
        match SETTINGS[i].1 {
            Opens::Extra(e) => self.extra_row_line(e, row_line(i)),
            // Off says what Off does (it kept saying "Quit keeps the moment", walk 2026-11-02).
            Opens::RememberQuit if !self.remember_quit => REMEMBER_OFF_LINE,
            Opens::RemindWhere if !self.remind_where => REMIND_OFF_LINE,
            Opens::BootScreen if self.boot_screen => BOOT_ON_LINE,
            Opens::Cartridge if self.cartridge => CARTRIDGE_ON_LINE,
            Opens::MomentPhotos if self.moment_photos && self.moment_photos_value() == PHOTOS_IN_PLAY => PHOTOS_IN_PLAY_LINE,
            Opens::MomentPhotos if self.moment_photos => PHOTOS_ON_LINE,
            // Android has no Button layout (Android's A confirms): its page has the symbols and Game buttons (RG Rotate
            // on Android, 05.12.2026, said "Which button confirms").
            Opens::Buttons if pocket_ui::device::android_profile() => BUTTONS_ANDROID_LINE,
            _ => row_line(i),
        }
    }

    /// The lowest a category's rows may reach on a screen `w`×`h`: over the hint
    /// bar, and over the top of the tallest of `lines` as `paint_desc` paints it (a gap above its capitals), the same
    /// for every row, so the list doesn't shift as the selection moves. It kept two lines and a gap as soon as one line
    /// didn't fit beside the hints, a row's height of empty screen on the Brick (hand test, 17.11.); the lines now take
    /// the column beside the hints first, as on every page of the Settings family (`kit::footer`).
    pub(crate) fn rows_bottom(&mut self, rows: &[usize], w: i32, h: i32) -> i32 {
        let mut bottom = pocket_ui::kit::hint_bar_top(h) - 16;
        for &i in rows {
            let line = self.settings_row_desc(i);
            if line.trim().is_empty() {
                continue;
            }
            // Beside the hints its row shows; with the focus on the symbols the rows keep the same room.
            let hints = self.settings_row_hints(i);
            let hints_at = w - NU_PAD - pocket_ui::kit::pill_width(&mut self.text, (w, h), hints);
            let (top, _) = pocket_ui::kit::footer_top(&mut self.text, line, w, h, hints_at, DESC_LINES);
            bottom = bottom.min(top - 10);
        }
        bottom
    }

    /// The hints of a category's row `i` while it is selected: Brightness and Volume (and Screen colour at Neutral)
    /// change with Left/Right; Screen colour off Neutral offers A for Neutral (A would do nothing at Neutral; the
    /// navigation explorer, 2026-11-07); a row that changes in place says Left/Right (A still changes it too); a page's
    /// row says A opens it.
    pub(crate) fn settings_row_hints(&self, i: usize) -> &'static [(&'static str, &'static str)] {
        let screen_colour = matches!(SETTINGS[i].1, Opens::ScreenColour);
        if matches!(SETTINGS[i].1, Opens::Brightness | Opens::Volume) || screen_colour && self.sys.look().warmth == 0 {
            &[("B", "Back"), ("< >", "Change"), ("X", "Shortcuts")]
        } else if screen_colour {
            &[("B", "Back"), ("< >", "Change"), ("X", "Shortcuts"), ("A", "Neutral")]
        } else if changes_in_place(SETTINGS[i].1) {
            &[("B", "Back"), ("< >", "Change"), ("X", "Shortcuts")]
        } else {
            &[("B", "Back"), ("X", "Shortcuts"), ("A", "Open")]
        }
    }

    /// The selected row's line `line` at the bottom beside the hints (that start at `hints_at`), as every page of the
    /// Settings family has it (`kit::footer_text`): its last line on the hints' line, the two lowest in the column beside
    /// them, the rest across the page in the room `rows_bottom` left.
    pub(crate) fn paint_desc(&mut self, c: &mut Canvas, line: &str, hints_at: i32) {
        pocket_ui::kit::footer_text(c, &mut self.text, line, hints_at, DESC_LINES, pal().text);
    }

    /// While a category's list with a value from `settings_values`' thread is painted: a read when one is due.
    pub(crate) fn settings_values_refresh(&self, rows: &[usize]) {
        if !rows.iter().any(|r| needs_facts(SETTINGS[*r].1)) {
            return;
        }
        let proxy = self.proxy.clone();
        let watcher = proxy.clone();
        values::watch(&self.sys.net(), move || {
            let _ = watcher.send_event(UserEvent::SettingsValues);
        });
        values::refresh(self.sys.shared_hw(), self.sys.net(), self.data_dir.clone(), move || {
            let _ = proxy.send_event(UserEvent::SettingsValues);
        });
    }

    /// The top of a category's list, instead of a title: the status pill at the right; at the left L1 drawn as its key,
    /// the symbol of every category this device has (`shown_groups`), the selected one in the text's colour with its name
    /// after it (its short name, `tab_label`, where the whole one doesn't fit), the others dimmed, and R1 drawn as its key.
    /// Where some category's short name doesn't fit beside the widest pill (German with Large text, the Brick) every
    /// category's name stands alone as the title and the symbols with L1 and R1 take a slim line under it: one layout for
    /// all categories, so L1/R1 never move the row or the rows (tests/settings_tabbar_stable.rs).
    /// L1 and R1 are hints (the navigation explorer reads them, `nav_probe::hint`), each symbol a tap that goes there. With
    /// the focus up here (`tabs`, `SettingsPage::Tabs`) the selected symbol and its name stand on the selection's paper, the
    /// focus mark. Returns where the rows start.
    pub(crate) fn paint_settings_header(&mut self, c: &mut Canvas, g: usize, tabs: bool) -> i32 {
        let pill_left = self.status_pill(c);
        let pill_left = self.paint_tv_profile_badge(c, pill_left);
        let shown = shown_groups();
        let n = shown.len() as i32;
        let at = shown.iter().position(|s| *s == g).unwrap_or(0) as i32;
        let name = SETTINGS_GROUPS[g].0;
        let left = NU_PAD + NU_BTN_PAD;
        // The keys and the symbols grow with the type beside them (Settings → Text size, a screen's density), as the hint
        // bar's keys do (`kit::hint_key`).
        let (sym, cap_h) = (sym_size(), cap_height());
        let cap_w = (self.text.width(Face::Body, CAP_PX, "L1") + 28).max(CAP_W + pocket_ui::type_scale::large_grow(CAP_PX));
        let symbols_w = n * sym + (n - 1).max(0) * SYM_GAP;
        // The room beside the widest pill (a two-digit hour, Wi-Fi, "100%, charging"), not beside today's, which changes
        // with the battery: the RG28XX's "15:48 24%, charging" squeezed the line that the plain clock left room for.
        let room = self.widest_pill_left(c) - 24 - left;
        // One layout for every category of this screen, language, style and text size, so that L1/R1 don't move the row
        // or the rows under it (the RG28XX's "Controls & sound" took a title line of its own and Look didn't, hand test of
        // 0.5.0): one line when every category's short name fits beside its symbol, else the title line on all of them.
        let widest = shown.iter().map(|&k| self.text.width(Face::Title, 50, tab_label(k))).max().unwrap_or(0);
        let one_line = header_fits(cap_w, symbols_w, widest, room);
        // On the line the whole name where it fits, else the short one; the hints (L1, R1) say the whole names.
        let full_w = self.text.width(Face::Title, 50, name);
        let tab = if header_fits(cap_w, symbols_w, full_w, room) { name } else { tab_label(g) };
        let name_w = if tab == name { full_w } else { self.text.width(Face::Title, 50, tab) };
        // The middle of the line the symbols are on, and where the rows start.
        let (mid, top) = if one_line {
            (pocket_ui::kit::header_top(c.h) + pocket_ui::kit::header_pill(c.h) / 2, pocket_ui::kit::header_bottom(c.h) + 12)
        } else {
            let fitted = self.text.fit(Face::Title, 50, name, pill_left - 24 - left);
            self.text.draw(c, Face::Title, 50, left, pocket_ui::kit::header_title(c.h), pal().chalk, &fitted);
            let line_top = pocket_ui::kit::header_bottom(c.h) + 2;
            (line_top + cap_h / 2, line_top + cap_h + 14)
        };
        let names = |k: i32| SETTINGS_GROUPS[group_after(&shown, g, k)].0.trim_end_matches('\u{200b}');
        let (prev, next) = (names(-1).to_string(), names(1).to_string());
        let retro = pocket_ui::retro::on();
        let mut x = left;
        for (key, button, label) in [("L1", Button::L1, prev.as_str()), ("R1", Button::R1, next.as_str())] {
            if key == "R1" {
                x += 16;
            }
            let (y, base) = (mid - cap_h / 2, mid + pocket_ui::type_scale::mid(CAP_PX));
            pocket_ui::kit::key_cap(c, &mut self.text, (x, y, cap_w, cap_h), key, CAP_PX, base, (pal().chip, pal().pill));
            self.hits.button(Area::new(x - 8, y - 10, cap_w + 16, cap_h + 20), button);
            pocket_ui::nav_probe::hint(c, (x, y, cap_w, cap_h), key, label);
            x += cap_w;
            if key == "L1" {
                x += 16;
                for (i, &k) in shown.iter().enumerate() {
                    let on = i as i32 == at;
                    // On the quiet chip (the focus in the rows) the symbol is the chip's letters' colour, `pill`.
                    let ink = if on && tabs { pal().ink } else if on && !one_line { pal().pill } else if on { pal().chalk } else { pal().dust };
                    let y = mid - sym / 2;
                    if on && (tabs || !one_line) {
                        // The paper round the symbol, and its name beside it on one line: where the focus is, or (the slim
                        // line under the title) which of the symbols the title names.
                        let paper = if one_line { (x - 14, pocket_ui::kit::header_top(c.h) + 4, sym + 12 + name_w + 28, pocket_ui::kit::chrome(NU_PILL - 8, c.h)) } else { (x - 8, y - 8, sym + 16, sym + 16) };
                        // Orange is the focus, as on a selected row; the slim line's marker of the category named above
                        // is the quiet chip while the focus is in the rows.
                        c.round_rect(paper.0, paper.1, paper.2, paper.3, 12, if tabs { pal().select } else { pal().chip });
                        if tabs {
                            pocket_ui::nav_probe::focus(c, paper);
                        }
                    }
                    if retro {
                        pocket_ui::retro::icon_sized(c, RETRO_ICONS[k], x, y, sym);
                        if !on {
                            c.shade_rect(x, y, sym, sym, pal().void, 130);
                        }
                    } else {
                        pocket_ui::ui_art::paint_tinted(c, pocket_ui::ui_art::Art::Icon(ICONS[k]), x, y, sym / ART, ink);
                    }
                    if SETTINGS_GROUPS[k].0 == "System" && self.update_dot() {
                        Self::paint_update_dot(c, x + sym, y + 4, 24);
                    }
                    // A tap goes there: as many presses of L1 or R1 as the shorter way round takes.
                    let steps = (i as i32 - at).rem_euclid(n.max(1));
                    let area = Area::new(x - SYM_GAP / 2, mid - cap_h / 2 - 10, sym + SYM_GAP, cap_h + 20);
                    if steps != 0 && steps <= n / 2 {
                        self.hits.presses(area, Button::R1, steps as u8);
                    } else if steps != 0 {
                        self.hits.presses(area, Button::L1, (n - steps) as u8);
                    }
                    x += sym;
                    if on && one_line {
                        x += 12;
                        self.text.draw(c, Face::Title, 50, x, pocket_ui::kit::header_title(c.h), if tabs { pal().ink } else { pal().chalk }, tab);
                        x += name_w;
                    }
                    if i + 1 < shown.len() {
                        x += SYM_GAP;
                    }
                }
            }
        }
        top
    }
}

impl App {
    /// The status pill's left edge (`App::status_pill`) with the widest it shows: the clock with two-digit numbers,
    /// Wi-Fi, and the battery full and charging.
    fn widest_pill_left(&mut self, c: &Canvas) -> i32 {
        use pocket_ui::status_corner::{Battery, Corner, Pill};
        let clock = pocket_ui::status_corner::clock().map_or_else(|| "88:88".to_string(), |t| widest_clock(&t));
        let widest = Corner { clock: Some(clock), wifi: true, battery: Some(Battery { percent: 100, charging: true }.label()) };
        let pill = Pill { right: c.w - NU_PAD, top: pocket_ui::kit::header_top(c.h), h: pocket_ui::kit::header_pill(c.h), px: NU_SMALL, pad: NU_BTN_PAD };
        let text = &mut self.text;
        pill.layout(&widest, |s| text.width(Face::Body, NU_SMALL, s)).map_or(pill.right, |(_, left)| left)
    }
}

/// The clock `t` ("9:05 AM", "13:28") with the widest figures and a two-digit hour ("88:88 AM", "88:88").
fn widest_clock(t: &str) -> String {
    let t: String = t.chars().map(|c| if c.is_ascii_digit() { '8' } else { c }).collect();
    if t.find(':') == Some(1) { format!("8{t}") } else { t }
}

/// The symbols' size on screen in the design (16 px art, `ART`, at twice its pixels), the room between them, and L1's
/// and R1's keys; the symbols and the keys grow with the text (`sym_size`, `cap_height`).
const SYM: i32 = 32;
const ART: i32 = 16;
const SYM_GAP: i32 = 18;
const CAP_W: i32 = 64;
const CAP_H: i32 = 44;
const CAP_PX: u32 = 28;

/// The category symbols' size at the text size in use: `SYM` grown as the type of the keys beside them, on whole
/// multiples of the art (`type_scale::symbol`).
fn sym_size() -> i32 {
    pocket_ui::type_scale::symbol(SYM, CAP_PX, ART)
}

/// L1's and R1's keys' height: `CAP_H`, taller by as much as Large makes their letters (Normal keeps every screen's
/// header as it was, the Brick's and the RG35XX Plus's too).
fn cap_height() -> i32 {
    CAP_H + pocket_ui::type_scale::large_grow(CAP_PX)
}

/// Category `k`'s name on the row of symbols where its whole name is too long there: the part before " & "
/// ("Screen & sound" → "Screen"), any name alike, so a new or renamed category needs no code here, only that part's
/// line in the language tables (`short_tab_names_are_translated`). The whole name stays the title of the two-line layout
/// and the L1/R1 hints' word.
fn tab_label(k: usize) -> &'static str {
    let name = SETTINGS_GROUPS[k].0;
    name.split(" & ").next().unwrap_or(name)
}

/// Whether L1, the symbols (`symbols_w` together), the selected one's name (`name_w`) and R1 fit on one line of `room`.
fn header_fits(cap_w: i32, symbols_w: i32, name_w: i32, room: i32) -> bool {
    2 * cap_w + 2 * 16 + symbols_w + 12 + name_w <= room
}

// ---- the host benchmark (`--snapshot bench-settings`, tests/settings_open.rs) ---------------------------------------

/// What `App::bench_settings` measured, in microseconds.
pub(crate) struct Bench {
    /// The first frame of the categories after the shelf's, as `draw` makes it (paint, page transition, quick
    /// settings, dialogs), and how many glyphs it had to draw for the first time.
    pub first_us: f64,
    pub first_glyphs: usize,
    /// And how many strings it ran through the German table's patterns (none: nothing on this page is made of numbers
    /// or names, and the lines `Text::fit` gives back are German already).
    pub first_patterns: usize,
    /// The same frame again, median of many.
    pub steady_us: f64,
    pub pill_us: f64,
    pub transition_us: f64,
}

impl App {
    /// One whole frame as the window paints it (the shelf's or Settings' page, the status corner, the page transition).
    fn settings_frame(&mut self, buf: &mut [u32], w: u32, h: u32) {
        let now = Instant::now();
        self.motion_frame_begin(now);
        self.paint_in_appearance(&mut Canvas::new(buf, w, h), &mut |app, c| {
            app.paint(c);
            app.motion_after_paint(c);
            app.sys.paint(c, &mut app.text, app.menu.is_none());
            if app.sys.is_open() {
                app.status_corner();
            }
            app.paint_leave(c);
        });
    }

    /// The first page of every category this device has, with the focus in the list and on the tab bar, each painted the
    /// way START or L1/R1 brings it (from the shelf's frame): how many pages, and the strings that ran the language table's
    /// patterns on the way (`--snapshot bench-settings-pages`, tests/settings_open.rs). Every row's value and name must be
    /// a line of the table, a name or a figure by now, never a string that needs the patterns tried (the first start of
    /// Settings on the Mini V2 paid a frame's worth for each).
    pub(crate) fn settings_pages_patterns(&mut self, w: u32, h: u32) -> (usize, usize, Vec<String>) {
        let mut buf = vec![0u32; (w * h) as usize];
        pocket_ui::status_corner::start(|| {});
        self.text.prewarm();
        self.text.finish_prewarm();
        // The shelf, as the player sees it before START.
        self.settings_page = None;
        for _ in 0..2 {
            self.hits.clear();
            self.paint(&mut Canvas::new(&mut buf, w, h));
        }
        self.settings_frame(&mut buf, w, h);
        let mut pages = 0;
        let before = self.text.pattern_runs();
        let mut seen = self.text.pattern_log().len();
        let mut found = Vec::new();
        for g in shown_groups() {
            let first = rows(g).first().copied().unwrap_or(0);
            for page in [SettingsPage::List(first), SettingsPage::Tabs(first)] {
                self.settings_page = None;
                self.settings_frame(&mut buf, w, h);
                self.settings_page = Some(page);
                self.settings_frame(&mut buf, w, h);
                pages += 1;
                let log = self.text.pattern_log();
                found.extend(log[seen.min(log.len())..].iter().map(|s| format!("{} / {}: {s}", SETTINGS_GROUPS[g].0, if matches!(page, SettingsPage::List(_)) { "list" } else { "tabs" })));
                seen = log.len();
            }
        }
        self.settings_page = None;
        (pages, self.text.pattern_runs() - before, found)
    }

    /// Paints the categories page the way the first frame after START does (the shelf was painted before, so its
    /// glyphs are in the cache), then again and again for the median, and the status pill and the page transition
    /// alone. The numbers are the host's; the test (`tests/settings_open.rs`) guards their order of magnitude.
    pub(crate) fn bench_settings(&mut self, w: u32, h: u32) -> Bench {
        let mut buf = vec![0u32; (w * h) as usize];
        // The status corner's thread, as the running pocket-ui has it (Wi-Fi and the battery come from memory).
        pocket_ui::status_corner::start(|| {});
        // The thread that draws the letters ahead of time (`Text::prewarm`) has long been done when START is pressed.
        self.text.prewarm();
        self.text.finish_prewarm();
        // Thread CPU time, not wall time: the test runs next to compiles, and a preempted frame is not a slow one.
        let cpu = || pocket_ui::run_ahead::thread_cpu_ms() * 1000.0;
        let us = |t: f64| cpu() - t;
        // The shelf, as the player sees it before START.
        self.settings_page = None;
        for _ in 0..2 {
            self.hits.clear();
            self.paint(&mut Canvas::new(&mut buf, w, h));
        }
        let frame = |app: &mut App, buf: &mut [u32]| app.settings_frame(buf, w, h);
        // The shelf's own frame has set the page; START opens the categories.
        frame(self, &mut buf);
        self.settings_page = Some(SettingsPage::List(first_row()));
        let (glyphs, patterns) = (self.text.drawn_on_the_spot(), self.text.pattern_runs());
        let t = cpu();
        frame(self, &mut buf);
        let (first_us, first_glyphs, first_patterns) = (us(t), self.text.drawn_on_the_spot() - glyphs, self.text.pattern_runs() - patterns);
        let median = |mut v: Vec<f64>| {
            v.sort_by(f64::total_cmp);
            v[v.len() / 2]
        };
        let (mut steady, mut pill, mut transition) = (vec![], vec![], vec![]);
        for _ in 0..101 {
            // Back to the shelf and to the categories again: a new page, a new transition each time.
            self.settings_page = None;
            frame(self, &mut buf);
            self.settings_page = Some(SettingsPage::List(first_row()));
            let t = cpu();
            frame(self, &mut buf);
            steady.push(us(t));
            let t = cpu();
            self.status_pill(&mut Canvas::new(&mut buf, w, h));
            pill.push(us(t));
            // The transition alone, on a finished picture.
            self.settings_page = None;
            frame(self, &mut buf);
            self.settings_page = Some(SettingsPage::List(first_row()));
            self.motion_frame_begin(Instant::now());
            self.paint(&mut Canvas::new(&mut buf, w, h));
            let t = cpu();
            self.motion_after_paint(&mut Canvas::new(&mut buf, w, h));
            transition.push(us(t));
        }
        Bench { first_us, first_glyphs, first_patterns, steady_us: median(steady), pill_us: median(pill), transition_us: median(transition) }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{app_android_extras, app_moonlight, app_pocket_sync, app_web, settings_back, settings_row, Opens, SETTINGS};
    use super::*;
    use pocket_ui::cozy_extras::Needs;

    /// A page's row ends in its angle on every row, whatever its value said; a row that changes in place never does,
    /// and only the selected one has its ‹ › (0.5.1: "How you like to play" opened a page with no angle, the on/off
    /// rows had no ‹ › and took no Left/Right).
    #[test]
    fn page_rows_keep_their_angle_and_only_the_selected_value_row_its_arrows() {
        assert_eq!(marked(Opens::Setup(Only::Play), "Enthusiast".into(), false), "Enthusiast >");
        assert_eq!(marked(Opens::Manual, ">".into(), true), ">");
        assert_eq!(marked(Opens::Sync, "Off >".into(), false), "Off >");
        assert_eq!(marked(Opens::ZoomInPause, "Off".into(), true), "‹ Off ›");
        assert_eq!(marked(Opens::ZoomInPause, "Off".into(), false), "Off");
        assert_eq!(marked(Opens::TextSize, "‹ Large ›".into(), false), "Large");
        assert_eq!(marked(Opens::BootScreen, "On".into(), true), "‹ On ›");
        // Every row of the tree is one or the other, never both: the hint and the keys follow the same list.
        for (name, opens, _) in SETTINGS.iter() {
            let (on, off) = (marked(*opens, "x".into(), true), marked(*opens, "x".into(), false));
            assert!(on.ends_with(" >") == !changes_in_place(*opens) && off.ends_with(" >") == !changes_in_place(*opens), "{name}: {on:?} {off:?}");
        }
    }

    /// The pill the tab row leaves room for: the widest figures of today's clock, a one-digit hour made two.
    #[test]
    fn the_widest_clock_has_two_digit_hours_and_eights() {
        assert_eq!(widest_clock("13:28"), "88:88");
        assert_eq!(widest_clock("9:05 AM"), "88:88 AM");
        assert_eq!(widest_clock("12:00 PM"), "88:88 PM");
    }

    /// The short names on the tab row are words every language table has (a new "X & Y" category needs a line for X).
    #[test]
    fn short_tab_names_are_translated() {
        for k in 0..SETTINGS_GROUPS.len() {
            let (full, short) = (SETTINGS_GROUPS[k].0.trim_end_matches('\u{200b}'), tab_label(k).trim_end_matches('\u{200b}'));
            assert!(full.starts_with(short), "{full} / {short}");
            if short == full {
                continue;
            }
            for lang in [pocket_ui::i18n::Lang::De, pocket_ui::i18n::Lang::Fr, pocket_ui::i18n::Lang::Es, pocket_ui::i18n::Lang::It, pocket_ui::i18n::Lang::Pt, pocket_ui::i18n::Lang::Ko] {
                assert_ne!(pocket_ui::i18n::tr_in(lang, tab_label(k)), tab_label(k), "{short} has no {lang:?} line");
            }
        }
    }

    fn category(name: &str) -> usize {
        SETTINGS_GROUPS
            .iter()
            .position(|c| c.0.trim_end_matches('\u{200b}') == name)
            .unwrap_or_else(|| panic!("no category {name:?}"))
    }

    /// Every row's line, in every language, fits whole in the lines it may take at the bottom at Large text, beside the
    /// widest hints a category shows (never cut with "…"). The first-day run (2026-10-26) found Playing and System cut
    /// short.
    #[test]
    fn every_line_fits_at_the_bottom() {
        use pocket_ui::type_scale::{self, TextSize};
        let mut text = pocket_ui::text::Text::new();
        text.set_translate(false);
        // Every line as a device with or without sticks can show it, in every language.
        let mut lines: Vec<String> = Vec::new();
        for lang in pocket_ui::i18n::Lang::ALL.into_iter().filter(|l| l.complete()) {
            let tr = |s: &str| match lang.table() {
                Some(t) => t.translate(s).unwrap_or_else(|| panic!("no {lang:?} line for {s:?}")).to_string(),
                None => s.to_string(),
            };
            for row in SETTINGS.iter() {
                lines.push(tr(row.2));
            }
            for note in [Needs::Sounds, Needs::CozyFull, Needs::MotionFull].map(Needs::note) {
                lines.push(tr(note));
            }
            lines.push(tr(REMEMBER_OFF_LINE));
            lines.push(tr(crate::app_cozy_extras::LIVED_IN_LINE));
            lines.push(tr(ADVANCED_ANDROID_LINE));
            lines.push(tr(ADVANCED_ANDROID_TV_LINE));
            lines.push(tr(ADVANCED_NEXTUI_LINE));
        }
        for size in TextSize::ALL {
            type_scale::set(size);
            for w in [1280, 1240, 1536] {
                let hints_at = w - NU_PAD - pocket_ui::kit::pill_width(&mut text, (w, 960), &[("B", "Back"), ("< >", "Change"), ("X", "Shortcuts"), ("A", "Neutral")]);
                for s in &lines {
                    let shown = desc_lines(&mut text, s, w, hints_at);
                    assert!(!shown.iter().any(|l| l.ends_with('…')), "{size:?} {w}: {s:?} is cut: {shown:?}");
                    // Every letter in order, spaces aside: lines break at a space or between two hanzi or kana.
                    let squeeze = |t: &str| t.replace(' ', "");
                    assert_eq!(squeeze(&shown.concat()), squeeze(s), "{size:?} {w}: {s:?} is shown whole: {shown:?}");
                }
            }
        }
        type_scale::set(TextSize::Normal);
    }

    #[test]
    fn a_device_without_sticks_has_no_stick_lights_row() {
        let leds = SETTINGS.iter().position(|s| matches!(s.1, Opens::Leds)).unwrap();
        assert!(shown_on(Opens::Leds, true, false) && !shown_on(Opens::Leds, false, false));
        assert!(shown_on(Opens::Tools, false, false), "everything else stays");
        assert!(rows(group_of(leds)).contains(&leds), "the test machine has sticks (it is no H700)");
    }

    #[test]
    fn the_tour_and_first_start_cards_follow_the_settings_rows() {
        use pocket_ui::features::{available_on, by_id, FEATURES};
        // A card exists on a device exactly when its Settings row does (no Stick lights on an H700 without sticks, no
        // Haptics, Sync, Tailscale, Tools or Performance & fan under NextUI).
        for (sticks, nextui_owned) in [(true, false), (false, false)] {
            for (id, opens) in [("leds", Opens::Leds), ("haptics", Opens::Haptics), ("sync", Opens::Sync), ("tailscale", Opens::Tailscale), ("tools", Opens::Tools), ("perf_fan", Opens::PerfFan)] {
                let card = available_on(sticks, nextui_owned).any(|(_, f)| f.id == id);
                assert_eq!(card, shown_on(opens, sticks, nextui_owned), "{id} (sticks {sticks}, NextUI {nextui_owned})");
            }
        }
        // A handheld with sticks keeps every card but TV mode's, which goes with its row where there is no TV output.
        let missing: Vec<_> = FEATURES.iter().filter(|f| f.todo.is_none() && !available_on(true, false).any(|(_, a)| a.id == f.id)).map(|f| f.id).collect();
        let no_tv = pocket_ui::device::hides_in("dock_mode", true, false, pocket_ui::device::android_profile());
        assert_eq!(missing, if no_tv { vec!["dock_mode_100"] } else { vec![] }, "a handheld with sticks keeps every card it has a row for");
        let all = available_on(true, false).count();
        assert_eq!(available_on(false, false).count(), all - 1, "an H700 without sticks loses Stick lights only");
        assert!(by_id("leds").is_some() || !pocket_ui::device::current().has_sticks());
    }

    #[test]
    fn a_connected_networks_name_is_painted_as_typed_not_translated() {
        let named = Some(values::Wifi::Connected(Some("Off".into())));
        assert!(typed_value(Opens::Setup(Only::Wifi), &named), "the Wi-Fi row with a name");
        assert!(!typed_value(Opens::Setup(Only::Games), &named), "no other row");
        for w in [Some(values::Wifi::Connected(None)), Some(values::Wifi::NotConnected), None] {
            assert!(!typed_value(Opens::Setup(Only::Wifi), &w), "Connected / Not connected stay words of the interface");
        }
    }

    #[test]
    fn the_flat_list_is_the_categories_one_after_another() {
        let mut names: Vec<&str> = SETTINGS_GROUPS.iter().flat_map(|c| c.1.iter().map(|r| r.0)).collect();
        names.extend(ADVANCED_ROWS.iter().map(|r| r.0));
        assert_eq!(SETTINGS.iter().map(|r| r.0).collect::<Vec<_>>(), names);
        for g in 0..SETTINGS_GROUPS.len() {
            for row in span(g) {
                assert_eq!(group_of(row), g);
                assert!(!is_advanced(row));
            }
        }
        for row in advanced_span() {
            assert!(is_advanced(row));
        }
        // Short lists: the point of the categories. Eight categories, ten rows at most per platform.
        assert!(SHOWN <= 8, "at most eight categories (Settings v2)");
        for (platform, android, darkos) in [("Linux", false, false), ("dArkOS", false, true), ("Android", true, false)] {
            // The port leaves out Cartridge mode, Time and Add-ons (`darkos::LEAVES_OUT`, applied by `hides_in` only in the port's Brick-feature build).
            let shown = |k: &str| (!pocket_ui::device::hides_in(k, true, false, android) || (darkos && k == "darkos_es")) && !(darkos && matches!(k, "cartridge" | "time" | "addons"));
            // Last restart is there only for 30 days after an unexpected restart (`shown_on`): ten rows that are always
            // there, and that one on top while it lasts.
            let seen = |c: &(&str, &[SettingsRow])| c.1.iter().filter(|r| device_key(r.1).is_none_or(shown) && !matches!(r.1, Opens::LastRestart)).count();
            for c in SETTINGS_GROUPS.iter() {
                assert!(seen(c) <= 10, "{} holds {} rows on {platform}: at most 10", c.0, seen(c));
            }
            assert!(!advanced_rows_in(true, false, android).is_empty(), "System › Advanced has rows on {platform}");
        }
        // And no category is a one-row stub where every row is there (Android's Connections holds Web companion alone).
        assert!(SETTINGS_GROUPS.iter().all(|c| c.1.len() >= 2), "every category holds at least 2 rows");
        let large_row = pocket_ui::type_scale::grown_in(pocket_ui::type_scale::TextSize::Large, 36) as i32 - 36;
        assert!(9 * (66 + large_row * 6 / 5) <= 1080 - 268, "nine Large rows fit on the page");
        let mut seen = std::collections::BTreeSet::new();
        assert!(SETTINGS.iter().all(|r| seen.insert(r.0)), "no row twice: settings_row finds rows by name");
    }

    /// Linux Connections holds Wi-Fi, Bluetooth and the five network services (Android shows only Web companion there);
    /// overlays and hardware tools sit inside `System › Advanced` (every row reachable and `settings_back` returns to its list).
    #[test]
    fn advanced_fold_holds_tinkerer_rows_and_connections_keeps_network_services() {
        let connections = category("Connections");
        assert_eq!(connections, 0);
        assert_eq!(
            SETTINGS_GROUPS[connections].1.iter().map(|r| r.0).collect::<Vec<_>>(),
            ["Wi-Fi", "Bluetooth", app_web::SETTINGS_NAME, "Remote access (SSH)", "Tailscale", "Syncthing", app_moonlight::SETTINGS_NAME]
        );
        let android: Vec<&str> = rows_in(connections, true, false, true).iter().map(|r| SETTINGS[*r].0).collect();
        assert_eq!(android, [app_web::SETTINGS_NAME], "Android's Connections holds only Web companion");
        for name in [app_web::SETTINGS_NAME, "Remote access (SSH)", "Tailscale", "Syncthing", app_moonlight::SETTINGS_NAME] {
            let at = settings_row(name);
            assert_eq!(SETTINGS[at].0, name, "{name} is a row of Settings");
            assert!(!is_advanced(at), "{name} lives in Connections, not System › Advanced");
            assert_eq!(group_of(at), connections, "{name} belongs to Connections");
            assert_eq!(settings_back(name), SettingsPage::List(at), "{name}: B returns to Connections");
        }
        for name in ["Time", "Tools", "Over the game", "Console boot screen"] {
            let at = settings_row(name);
            assert_eq!(SETTINGS[at].0, name, "{name} is a row of Settings");
            assert!(is_advanced(at), "{name} lives in System › Advanced");
            assert_eq!(settings_back(name), SettingsPage::Advanced(at), "{name}: B returns to Advanced");
        }
        // Controller setup & Test buttons belong in Controls; Shelf space & RomM lead Games (never buried in Advanced).
        let controls = category("Controls");
        let games = category("Games");
        let adv_names: Vec<&str> = ADVANCED_ROWS.iter().map(|r| r.0).collect();
        for (name, owner) in [
            (super::super::app_buttons::CONTROLLERS_NAME, controls),
            (super::super::app_test_buttons::SETTINGS_NAME, controls),
            ("Shelf space", games),
            (super::super::app_romm::SETTINGS_NAME, games),
        ] {
            assert!(!adv_names.contains(&name), "{name} must not sit in System › Advanced: {adv_names:?}");
            let at = settings_row(name);
            assert!(!is_advanced(at), "{name} is a direct category row");
            assert_eq!(group_of(at), owner, "{name} belongs in its direct category");
            assert_eq!(settings_back(name), SettingsPage::List(at), "{name}: B returns to its owning category row");
        }
        for name in ["Tailscale", "Remote access (SSH)", "Syncthing", app_moonlight::SETTINGS_NAME] {
            assert!(!rows_in(connections, true, false, true).contains(&settings_row(name)), "Android hides {name}");
        }
        for name in ["Tailscale", "Remote access (SSH)", "Syncthing"] {
            assert!(!rows_in(connections, false, true, false).contains(&settings_row(name)), "host-owned networking hides {name}");
        }
        // Up/Down inside Advanced wrap cleanly through the visible advanced rows.
        let adv = advanced_rows();
        assert!(adv.len() >= 6, "Linux Advanced holds the remaining tinkerer rows: {}", adv.len());
        assert_eq!(advanced_input(adv[0], Button::Up), Some(SettingsPage::Advanced(*adv.last().unwrap())));
        assert_eq!(advanced_input(*adv.last().unwrap(), Button::Down), Some(SettingsPage::Advanced(adv[0])));
        assert_eq!(advanced_input(adv[0], Button::Down), Some(SettingsPage::Advanced(adv[1])));
    }

    #[cfg(feature = "brick")]
    const REMOTE: &str = "Remote access (SSH)";

    #[cfg(feature = "brick")]
    fn connections() -> Vec<&'static str> {
        rows(category("Connections")).iter().map(|r| SETTINGS[*r].0).collect()
    }

    /// PaperPlaneOS without our SSH server: no row, and no empty line in its place.
    #[cfg(feature = "brick")]
    #[test]
    fn paperplane_has_no_remote_access_row_without_its_server() {
        crate::hosts::check_hosts(|h| if h == "paperplane" { assert!(!connections().contains(&REMOTE), "{:?}", connections()) });
    }

    /// With it the row is at its place in Connections, once, and B leads from the page back to it.
    #[cfg(feature = "brick")]
    #[test]
    fn paperplane_has_the_remote_access_row_with_its_server() {
        let image = tempfile::tempdir().unwrap();
        for file in ["device.conf", "dropbearmulti"] {
            std::fs::write(image.path().join(file), "").unwrap();
        }
        let env = |cmd: &mut std::process::Command, _: &str| { cmd.env("PPWIFI_DEVICE_CONF", image.path().join("device.conf")).env("BRICK_HW", image.path().join("brick-hw")); };
        crate::hosts::check_hosts_with(env, |h| if h == "paperplane" {
            let names = connections();
            let at = names.iter().position(|n| *n == REMOTE).unwrap_or_else(|| panic!("{names:?}"));
            assert_eq!((names[at - 1], names.iter().filter(|n| **n == REMOTE).count()), (app_web::SETTINGS_NAME, 1));
            assert_eq!(settings_back(REMOTE), SettingsPage::List(settings_row(REMOTE)));
        });
    }

    /// 0.10: Linux Connections holds all seven wireless & network service rows (and none remain in `ADVANCED_ROWS`);
    /// Android's Connections tab holds only Web companion (0.12) and Android keeps Android extras + Pocket Sync in System.
    #[test]
    fn linux_connections_holds_all_seven_rows_and_android_shows_only_web_companion() {
        let connections = category("Connections");
        let system = category("System");
        let want_connections = [
            "Wi-Fi",
            "Bluetooth",
            app_web::SETTINGS_NAME,
            "Remote access (SSH)",
            "Tailscale",
            "Syncthing",
            app_moonlight::SETTINGS_NAME,
        ];
        let linux_connections: Vec<&str> = rows_in(connections, true, false, false).iter().map(|i| SETTINGS[*i].0).collect();
        assert_eq!(linux_connections, want_connections, "Linux Connections has all 7 rows in order");

        let adv_names: Vec<&str> = ADVANCED_ROWS.iter().map(|r| r.0).collect();
        for name in want_connections {
            assert!(!adv_names.contains(&name), "{name} must not remain in ADVANCED_ROWS: {adv_names:?}");
            let at = settings_row(name);
            assert_eq!(settings_back(name), SettingsPage::List(at), "{name} returns to Connections list");
        }

        let android_groups = shown_groups_in(true, false, true);
        assert!(android_groups.contains(&connections), "Android shows Connections for Web companion: {android_groups:?}");
        let android_connections: Vec<&str> = rows_in(connections, true, false, true).iter().map(|i| SETTINGS[*i].0).collect();
        assert_eq!(android_connections, [app_web::SETTINGS_NAME], "Android's Connections holds only Web companion");

        let android_system: Vec<&str> = rows_in(system, true, false, true).iter().map(|i| SETTINGS[*i].0).collect();
        assert!(android_system.contains(&app_android_extras::SETTINGS_NAME), "Android keeps Android extras in System: {android_system:?}");
        assert!(android_system.contains(&app_pocket_sync::SETTINGS_NAME), "Android keeps Pocket Sync in System: {android_system:?}");
    }

    /// 0.9: START opens on Look on every platform (Linux, Brick, dArkOS and Android), not on Connections.
    #[test]
    fn start_opens_look_on_every_platform() {
        assert_eq!(first_group_in(false), category("Look"));
        assert_eq!(first_group_in(true), category("Look"));
        let all: Vec<usize> = (0..SHOWN).collect();
        assert_eq!(start_group(&all), category("Look"));
        let android = first_group_in(true);
        assert!(!rows_in(android, true, false, true).is_empty());
        assert_eq!(first_group(), category("Look"), "Linux opens Settings on Look too");
    }

    /// System → Advanced's footer copy matches the rows visible on each platform profile (Android TV hides Run in background;
    /// NextUI owns overlays and hardware tools itself).
    #[test]
    fn advanced_description_matches_visible_rows_per_profile() {
        let adv = SETTINGS.iter().position(|r| matches!(r.1, Opens::Advanced)).expect("Advanced row");
        assert_eq!(row_line_in(adv, false), "Overlays, performance, boot screens and extra tools.");
        {
            let _tv = pocket_ui::tv_mode::for_this_thread(false);
            assert_eq!(row_line_in(adv, true), ADVANCED_ANDROID_LINE);
        }
        {
            let _tv = pocket_ui::tv_mode::for_this_thread(true);
            assert_eq!(row_line_in(adv, true), ADVANCED_ANDROID_TV_LINE);
        }
    }

    /// Every row lives in its category (and in System › Advanced), in order, within the 10-row limit per platform:
    /// Controller setup and Test buttons live in Controls; Emulators and Photos of big moments live in Playing;
    /// Shelf space and RomM sit at the top of Games; Android exposes Hidden games directly in Games instead of Storage.
    #[test]
    fn every_row_is_in_its_category_of_settings_09() {
        let tree: Vec<(&str, Vec<&str>)> = SETTINGS_GROUPS.iter().map(|c| (c.0.trim_end_matches('\u{200b}'), c.1.iter().map(|r| r.0).collect())).collect();
        let want: [(&str, &[&str]); 8] = [
            ("Connections", &["Wi-Fi", "Bluetooth", "Web companion", "Remote access (SSH)", "Tailscale", "Syncthing", "PC streaming"]),
            ("Look", &["Layout", "Appearance", "Style", "Theme", "Text size", "Motion", "Game start animation", "Cozy extras", "Seasons"]),
            ("Screen & sound", &["Brightness", "Volume", "Night light", "Lower screen", "While playing", "Menu sounds", "Case sounds", "Mono audio", "Clock", "Headphone pause", "TV dock mode"]),
            ("Controls", &["Buttons", "Controller setup", "Test buttons", "Haptics", "Game rumble", "LEDs"]),
            ("Playing", &["Emulators", "On start", "Continue where I quit", "Remind me where I was", "Screen frames", "Photos of big moments", "RetroAchievements"]),
            ("Games", &["Shelf space", "RomM", "Add games", "Box art & downloads", "Game check", "Move from another card", "Import saves", "Systems on the shelf", "Hidden games", "Curator", "Screenshots", "Ports & apps"]),
            ("System", &["Back to EmulationStation", "Updates", "Language", "Home app", "Android extras", "Sleep & power", "Battery", "Storage", "Save backup", "Artwork storage", "Pocket Media", "Add-ons", "Pocket Sync", "Backup & reset", "Kids mode", "Advanced"]),
            ("Help & tools", &["Shortcuts", "Manual", "Tour", "How you like to play", "First-start setup", "Organize multi-disc games", "Discord & feedback", "Report a problem", "Last restart", "Licences", "About"]),
        ];
        let want: Vec<(&str, Vec<&str>)> = want.iter().map(|(c, r)| (*c, r.to_vec())).collect();
        assert_eq!(tree, want);
        let adv: Vec<&str> = ADVANCED_ROWS.iter().map(|r| r.0).collect();
        assert_eq!(adv, [
            "Time", "Screen colour", "Console boot screen",
            "Over the game", "Zoom in the pause menu", "Performance & fan",
            "Existing game lists", "Import existing library", "Cartridge mode", "Tools",
            "Run in background",
        ]);
        // The switches keep their pages and values: only the place moved.
        assert!(matches!(SETTINGS[settings_row("Game start animation")].1, Opens::Animations));
        assert!(matches!(SETTINGS[settings_row("Menu sounds")].1, Opens::Sounds));
        assert!(matches!(SETTINGS[settings_row("Controller setup")].1, Opens::Controllers));
        // Stale copy regressions: Style no longer mentions retired Pixel font; Needs::CozyFull names Game start animation (Look).
        let style_desc = SETTINGS[settings_row("Style")].2;
        assert!(!style_desc.contains("Pixel"), "Style line no longer names retired Pixel font: {style_desc}");
        let cozy_note = Needs::CozyFull.note();
        assert!(cozy_note.contains("Game start animation") && !cozy_note.contains("Animations on Cozy (Playing)"), "{cozy_note}");
        // Android: Controls keeps Buttons and Game rumble, Screen & sound is display & audio only, Playing has Emulators & photos, Games starts with Shelf space & RomM and exposes Hidden games directly.
        let android = |g: usize| rows_in(g, true, false, true).iter().map(|i| SETTINGS[*i].0).collect::<Vec<_>>();
        assert_eq!(android(category("Controls")), ["Buttons", "Game rumble"]);
        assert_eq!(android(category("Screen & sound")), ["Brightness", "Volume", "Menu sounds", "Case sounds", "Mono audio", "Headphone pause", "TV dock mode"]);
        assert_eq!(android(category("Playing")), ["Emulators", "Remind me where I was", "Screen frames", "Photos of big moments", "RetroAchievements"]);
        assert_eq!(android(category("Games")), ["Shelf space", "RomM", "Add games", "Box art & downloads", "Game check", "Systems on the shelf", "Hidden games", "Curator", "Screenshots", "Ports & apps"]);
        // Controller setup's line names where pairing is, only where that row is.
        let ctl = settings_row("Controller setup");
        assert!(row_line_in(ctl, false).contains("Connections › Bluetooth"), "{}", row_line_in(ctl, false));
        assert!(!row_line_in(ctl, true).contains("Bluetooth"), "Android pairs in its own settings");
    }

    /// Each category its own symbol (Settings v2): the controller is Controls', the loudspeaker Screen & sound's, and
    /// Playing has the play button, so no symbol means two things in the row.
    #[test]
    fn every_category_has_a_symbol_of_its_own() {
        use pocket_ui::ui_art::Icon;
        assert_eq!(ICONS[category("Controls")], Icon::Playing, "the gamepad");
        assert_eq!(ICONS[category("Screen & sound")], Icon::Sound);
        assert_eq!(ICONS[category("Playing")], Icon::Play);
        assert_eq!(RETRO_ICONS[category("Controls")], pocket_ui::retro::Icon::Playing, "Retro's controller");
        assert_eq!(RETRO_ICONS[category("Playing")], pocket_ui::retro::Icon::Continue, "Retro's play button");
        for (k, i) in ICONS.iter().enumerate() {
            assert!(ICONS.iter().skip(k + 1).all(|j| j != i), "{i:?} twice");
        }
        for (k, i) in RETRO_ICONS.iter().enumerate() {
            assert!(RETRO_ICONS.iter().skip(k + 1).all(|j| j != i), "Retro {i:?} twice");
        }
    }

    /// Settings in seven categories (2026-10-30): every choice has a row, none only on a button (Y, R1, L1, X, R2 on the look
    /// page were the only way to some), and each is in one place.
    #[test]
    fn every_choice_has_one_row_of_its_own() {
        for name in ["Layout", "Appearance", "Theme", "Style", "Text size", "Screen colour", "Systems on the shelf", "Game start animation", "Motion", "Buttons", "Language"] {
            assert_eq!(SETTINGS.iter().filter(|r| r.0 == name).count(), 1, "{name}: one row");
        }
        let opens: Vec<String> = SETTINGS.iter().map(|r| match r.1 {
            Opens::Setup(only) => format!("Setup({only:?})"),
            Opens::Extra(e) => format!("Extra({e:?})"),
            o => format!("{:?}", std::mem::discriminant(&o)),
        }).collect();
        let mut seen = std::collections::BTreeSet::new();
        assert!(opens.iter().all(|o| seen.insert(o)), "no page or switch twice: {opens:?}");
    }

    /// What takes up each row Android's handheld view shows (HANDHELD-LEFTOVERS, 2026-11-13). A row there is a switch that does
    /// something on Android: the Linux interface itself reads it (the shelf, its pages and sounds), the player is handed it
    /// (`android_handheld::launch_settings`, `GamePicture`), or it is Android's own page. A new row has no entry until somebody
    /// has looked at who reads it on Android; then this test fails and says so.
    const ANDROID_ROWS: &[(&str, &str)] = &[
        ("Layout", "the shelf"),
        ("Systems on the shelf", "the shelf"),
        ("Cozy extras", "the shelf (including Lived-in shelf); the player is handed extras"),
        ("Seasons", "the Shelf and the Cabinet, which the handheld view paints too (`app_seasons`)"),
        ("Shelf space", "Home, the systems' rows and the crate (`app_crate`)"),
        ("Appearance", "every page"),
        ("Theme", "every page and the Shelf and Cabinet's room; handed to the player"),
        ("Style", "every page; the font is handed to the player"),
        ("Text size", "every page; handed to the player"),
        ("Game start animation", "the shelf; handed to the player as cozy"),
        ("Motion", "every page; handed to the player"),
        ("Brightness", "this app's window (`android_controls`), as the quick settings' row"),
        ("Volume", "the media volume (`android_controls`), as the quick settings' row"),
        ("Menu sounds", "the UI sounds (AAudio)"),
        ("Case sounds", "the shelf"),
        ("Mono audio", "pocket-core and the app's own sounds (`audio::set_mono`, `android_handheld::launch_settings`)"),
        ("Headphone pause", "the player's disconnect auto-pause and mute (`audio::set_headphone_pause`, `android_handheld::launch_settings`, `AudioRoute`)"),
        ("TV dock mode", "non-destructive TV profile overlay on external displays, larger couch text, 16:9 Cabinet, and external controller as Player 1 (`app_dock_mode`, `dock_mode`, `android_pads`)"),
        ("Remind me where I was", "the shelf's Where was I"),
        ("Console boot screen", "the player: its switch from this view's settings, the BIOS from its private folder (`boot_screen`)"),
        ("Buttons", "the hints; the prompts are handed to the player"),
        ("Game rumble", "the player: rumble in every game, handed over at the start (`android_handheld::launch_settings`, `rumble::player_games_rumble`)"),
        ("Screen frames", "the frame every game starts with (`options` globals, `GamePicture`)"),
        ("RetroAchievements", "the player scores into the shared tallies"),
        ("Add games", "Android's ROMs folders"),
        ("Game check", "the library"),
        ("Box art & downloads", "box art, the cheat database (`cheat_data::Source::for_android`, handed to the player at the start) and the starter pack"),
        ("Curator", "the shelf"),
        ("Photos of big moments", "the player's camera (`album::Camera` in android/player/src/player.rs) and the case's album; no Also in play there"),
        ("Emulators", "each console's Runs on: the player or the emulator app a game starts with (`app_runs_on_android`, launcher.json, the Mobile view's Plays with)"),
        ("Screenshots", "the player's Screenshot (Options) in the app's folder, which this view's gallery reads (`POCKETUI_SCREENSHOTS`, `screenshot_name`)"),
        ("Ports & apps", "the Ports & apps shelf (app_android_games, launcher.json's choices)"),
        ("RomM", "the shelf's RomM games and their downloads (`app_romm`, `romm_net::AndroidNet`)"),
        ("Language", "every page; handed to the player"),
        ("Home app", "Android's Home role (`app_android::ask_home_app`, `RoleManager`)"),
        ("Android extras", "Android's settings, Shizuku and the pause menu over other emulator apps (`app_android_extras`, Extras.java)"),
        ("Run in background", "Android's battery optimisation (`app_android::ask_battery_exempt`, `PowerManager`)"),
        ("Updates", "Android's signed list and installer (app_update_hint)"),
        ("Pocket Sync", "Pocket-to-Pocket sync with the player's saves (pocket_sync::Layout::android, app_android::pocket_sync_layout)"),
        ("First-start setup", "the setup"),
        ("Organize multi-disc games", "scans direct writable ROM folders for multi-disc sets and writes .m3u playlists beside them, explaining All files access for read-only SAF folders (`app_multidisc`, `multidisc`)"),
        ("How you like to play", "the setup"),
        ("Tour", "the cards"),
        ("Shortcuts", "one-page core shortcuts cheat sheet"),
        ("Manual", "the manual"),
        ("About", "the page"),
        ("Discord & feedback", "the page: the community's invite as a QR code, the same on every platform (`app_community`)"),
        ("Report a problem", "Android's share sheet or clipboard (`app_report::android_report`, as the Mobile view)"),
        ("Licences", "a page of the manual made from the APK's core list (`android_licences`, `manual::android_pages`)"),
        ("Last restart", "a crash of the handheld view's own process leaves its code (`crash::install` in `main`, `restart_code`); A says it in words"),
        ("Web companion", "the companion's server in the shared library, on the Wi-Fi at port 8080 (`web::PORT`, `app_web`)"),
        ("Hidden games", "Android direct entry to Hidden games (`storage_page::ANDROID_ROWS`): what Hide from the shelf put away comes back here"),
        ("Artwork storage", "where every cover, game picture and manual is looked up and downloaded to: internal storage or a microSD card's pocket-ui-media folder (`app_media_place`, `media_place`)"),
        ("Pocket Media", "its switch and folders, for the system's own player (`app_media`, `pocket_media::backend`)"),
        ("Save backup", "visible pocket-ui/ save mirror (saves, states, central settings and standalone emulator snapshots) plus ZIP export/import (`app_save_backup`, `android_save_mirror`, SaveBackup.java)"),
        ("Import existing library", "unified zero-risk migration on Android (All-Files & SAF battery saves into app-private + pocket-ui/ mirror, favourites, ratings and read-only legacy state count; `app_migration`, `android_save_import`)"),
        ("Advanced", "System › Advanced: Console boot screen, Import existing library and Run in background"),
    ];

    /// The class behind "First-start setup names Wi-Fi" and "Screen frame offers Glow": every row of Settings that Android's handheld
    /// view shows is one something there reads (`ANDROID_ROWS` names who), and every row that nothing reads is out. Zoom in the pause
    /// menu, Over the game, Continue where I quit and Screenshots were switches that did nothing on Android.
    #[test]
    fn every_settings_row_android_shows_has_an_effect_there() {
        let mut shown: Vec<&str> = Vec::new();
        for g in 0..SETTINGS_GROUPS.len() {
            shown.extend(rows_in(g, true, false, true).iter().map(|i| SETTINGS[*i].0));
        }
        shown.extend(advanced_rows_in(true, false, true).iter().map(|i| SETTINGS[*i].0));
        for row in &shown {
            assert!(ANDROID_ROWS.iter().any(|(n, _)| n == row), "Android shows the row {row:?}, and nothing says who reads it there: hide it (device::ANDROID_HIDES) or name its reader in ANDROID_ROWS");
        }
        for (name, _) in ANDROID_ROWS {
            assert!(shown.contains(name), "ANDROID_ROWS lists {name:?}, which Android does not show");
        }
        for gone in ["Zoom in the pause menu", "Over the game", "Continue where I quit"] {
            assert!(!shown.contains(&gone), "{gone} on Android");
        }
        // Game rumble is the player's (29.11.2026): it rumbles with the controller's or the handheld's vibrator; Haptics stays out.
        assert!(shown.contains(&"Game rumble") && !shown.contains(&"Haptics"), "Game rumble without Haptics on Android: {shown:?}");
        let line = (0..SETTINGS.len()).find(|i| matches!(SETTINGS[*i].1, Opens::GameRumble)).map(|i| row_line_in(i, true)).unwrap();
        assert!(!line.contains("Quick settings"), "Android's quick settings have no Rumble row: {line}");
        // Screenshots shows the player's (29.11.2026): it saves where this view's gallery reads (`POCKETUI_SCREENSHOTS`).
        assert!(shown.contains(&"Screenshots"), "Screenshots on Android: {shown:?}");
        let line = (0..SETTINGS.len()).find(|i| matches!(SETTINGS[*i].1, Opens::Screenshots)).map(|i| row_line_in(i, true)).unwrap();
        assert!(!line.contains("HOME + A") && line.contains("Options"), "Android's Screenshots row names its own way: {line}");
        let mut linux: Vec<&str> = (0..SETTINGS_GROUPS.len()).flat_map(|g| rows_in(g, true, false, false)).map(|i| SETTINGS[i].0).collect();
        linux.extend(advanced_rows_in(true, false, false).iter().map(|i| SETTINGS[*i].0));
        for kept in ["Zoom in the pause menu", "Over the game", "Continue where I quit", "Screenshots"] {
            assert!(linux.contains(&kept), "{kept} stays on Linux");
        }
    }

    /// Words of the Linux handheld, in the three languages, that no page of Android's handheld view may say: it runs no ROCKNIX or
    /// pocket-core, has no SD-card folders, Wi-Fi, Bluetooth, fan or power rows of ours, no file sharing, no rewind, no Zoom in the
    /// pause menu, START + Vol keys or "Pocket" (ANDROID-READINESS 13.11.: the Odin 2 Mini's Tour, Manual, quick settings,
    /// RetroAchievements and Runs on pages said them). A phrase is found anywhere, a single word as a word ("fan", not "fans").
    const LINUX_ONLY_WORDS: &[&str] = &[
        "ROCKNIX", "pocket-core", "EmulationStation", "SD card", "SD-Karte", "tarjeta SD", "Wi-Fi", "WLAN", "Bluetooth", "fan", "Lüfter",
        "ventilador", "Pocket", "Vol+", "Vol-", "file sharing", "Dateifreigabe", "share them",
        "freigeben", "compartirlos", "Zoom in the pause menu", "Lupe", "lupa", "Power off", "Sleep & power", "START in the pause menu",
        "An emulator app on this device can play", "Linux handheld", "Linux-Handheld", "consola con Linux", "Screen colour",
        "Bildschirmfarbe", "Color de pantalla",
    ];

    fn names_word(text: &str, word: &str) -> bool {
        if word.chars().all(char::is_alphanumeric) {
            text.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '+')).any(|w| w == word)
        } else {
            text.contains(word)
        }
    }

    /// Every text Android's handheld view shows where the Linux handheld's words once stood, by page: `(page, translated, texts)`.
    /// The manual is English on every device (`paint_manual`), the rest goes through the language tables. A new Android page with
    /// its own words belongs here.
    fn android_texts() -> Vec<(&'static str, bool, Vec<String>)> {
        use pocket_ui::features::{available_in, basic_in, line_in, BASICS};
        let own = |v: Vec<&str>| v.into_iter().map(String::from).collect::<Vec<_>>();
        vec![
            ("Tour: the basics", true, own(BASICS.iter().map(|b| basic_in(b, true)).flat_map(|b| [b.title, b.text, b.place]).collect())),
            ("Tour and first start: the feature cards", true, own(available_in(true, false, true).flat_map(|(_, f)| [f.title, line_in(f, true), f.place]).collect())),
            ("Quick settings", true, own([pocket_ui::quick::Row::Brightness, pocket_ui::quick::Row::Volume].map(|r| pocket_ui::quick_paint::level_line(r, true)).to_vec())),
            // 0.9.1: the drawer of every app (Quick settings › All apps, X on Ports & apps).
            ("All apps", true, own(pocket_ui::android_apps::WORDS.iter().copied().chain([pocket_ui::quick::Row::Apps.label(), pocket_ui::quick_paint::APPS_HELP]).collect())),
            ("Runs on without a download channel", true, vec![
                pocket_ui::emu_choice_page::closed_line(&[]),
                pocket_ui::emu_choice_page::closed_line(&[("org.ppsspp.ppsspp".into(), "PPSSPP".into())]),
            ]),
            ("RetroAchievements", true, own(pocket_ui::achievements_page::about_in(true).into_iter().chain([pocket_ui::achievements_page::password_note_in(true)]).collect())),
            ("Shortcuts", true, own(crate::app_shortcuts::android_lines())),
            ("Discord & feedback", true, own(crate::app_community::lines())),
            ("Manual", false, own(pocket_ui::manual::ANDROID_PAGES.iter().map(|(_, md)| *md).collect())),
            ("First start: the welcome", true, vec![pocket_ui::setup::welcome_title(true).to_string()]),
            ("Android extras", true, own(pocket_ui::android_extras::every_line())),
            // RG556 QA 06.12.2026: the console page's heading and its Credits' lead-ins said "On this Pocket".
            ("Console page and its Credits", true, own(std::iter::once(pocket_ui::console_page::here_heading(true)).chain(pocket_ui::credits_page::lead_ins(true)).collect())),
            ("Runs on where only an app plays", true, ["wiiu", "gamecube", "ps2", "3ds", "xbox"].iter().filter_map(|s| pocket_ui::consoles::app_missing(s)).collect()),
            ("Tour: Big text's picture", true, pocket_ui::feature_previews::easy_to_read_rows().into_iter().map(|(name, _)| name.to_string()).collect()),
            // "Read your games", a sheet of ours since 26.11.2026 (before: Java's dialog with its own languages).
            ("Read your games", true, {
                use crate::app_android_files::*;
                own(vec![
                    TITLE, WHAT, SAVES, WITHOUT, ALLOW, PICK,
                    pocket_ui::setup::ALLOW_FILES_LABEL,
                    pocket_ui::setup::ALLOW_FILES_STATE,
                    pocket_ui::setup::ALLOW_FILES_NOTE,
                ])
            }),
            // 0.12: the web companion on Android (its own notes: home network, port 8080, every browser pairs).
            ("Web companion", true, crate::app_web::android_lines()),
            ("Pocket TV", true, crate::app_pocket_tv::android_lines()),
            ("Save backup", true, {
                use crate::app_save_backup::*;
                own(vec![
                    SETTINGS_NAME, SETTINGS_LINE, ROW_MIRROR, ROW_STANDALONE, ROW_MIRROR_NOW, ROW_RESTORE_FOLDER,
                    MIRROR_ABOUT, STANDALONE_ABOUT, MIRROR_NOW_ABOUT, RESTORE_ABOUT, MIRROR_BUSY, RESTORE_BUSY,
                    MIRROR_OFF_NOTE, MIRROR_NO_ACCESS, MIRROR_UNAVAILABLE, MIRROR_NOT_FOUND, STARTUP_RESTORED,
                    pocket_ui::android_save_mirror::EARLIER_KEPT,
                    ABOUT, CHOOSE_FILE, PLACING, ASK_WHICH, KEEP_HERE, USE_BACKUP, STOPPED, FAILED_READ, NO_ROOM, FINISH_IMPORT,
                    CHOOSE_AGAIN, GO_ON, CONTINUE_IMPORT, FILE_GONE, WAITS, FINISHED,
                    pocket_ui::save_transfer::NOT_IMPORTED, pocket_ui::save_import::PENDING, pocket_ui::save_import::MISSING,
                    pocket_ui::save_copy::SAVES_IN_USE,
                ])
            }),
        ]
    }

    /// The class behind "the Tour promises Wi-Fi, Bluetooth, fan and power", "Manual is the ROCKNIX guide", "Vol+ on Android" and
    /// "an emulator app can play it" with no app (Odin 2 Mini, 13.11.): no Android page names what only Linux has, in any language.
    /// Linux keeps its words (the same table on Linux finds them), so the test can see them.
    #[test]
    fn android_pages_name_nothing_only_linux_has() {
        let mut found = Vec::new();
        for (page, translated, texts) in android_texts() {
            let langs: Vec<pocket_ui::i18n::Lang> = if translated { pocket_ui::i18n::Lang::ALL.to_vec() } else { vec![pocket_ui::i18n::Lang::En] };
            for text in &texts {
                for lang in &langs {
                    let shown = if translated { pocket_ui::i18n::tr_in(*lang, text) } else { text.clone() };
                    // A console's or handheld's own brand name or cross-platform Pocket Sync / Pocket TV / Pocket Media feature names are not Linux-only words.
                    let shown = shown.replace("Neo Geo Pocket", "Neo Geo").replace("Retroid Pocket", "Retroid").replace("Pocket Sync", "").replace("Pocket TV", "").replace("Pocket Media", "");
                    for word in LINUX_ONLY_WORDS.iter().filter(|w| names_word(&shown, w)) {
                        found.push(format!("{page} ({lang:?}) says {word:?}: {shown:?}"));
                    }
                }
            }
        }
        assert!(found.is_empty(), "Android's handheld view names what only Linux has:\n{}", found.join("\n"));
        // The same pages on Linux keep their words.
        let tour: Vec<&str> = pocket_ui::features::BASICS.iter().map(|b| pocket_ui::features::basic_in(b, false).text).collect();
        assert!(tour.iter().any(|t| t.contains("Wi-Fi")) && tour.iter().any(|t| t.contains("SD card")), "{tour:?}");
        assert!(pocket_ui::quick_paint::level_line(pocket_ui::quick::Row::Brightness, false).contains("Vol+"));
        assert!(pocket_ui::achievements_page::about_in(false)[0].contains("pocket-core"));
        assert!(pocket_ui::manual::PAGES[0].1.contains("ROCKNIX"));
        assert_eq!(pocket_ui::setup::welcome_title(false), "Welcome to your Pocket");
        assert_eq!(pocket_ui::console_page::here_heading(false), "On this Pocket");
    }

    /// The emulator app the line names is one the phone has; without one the line says so, and never names an app.
    #[test]
    fn a_closed_channel_names_an_app_only_where_the_phone_has_one() {
        use pocket_ui::emu_choice_page::closed_line;
        let with = closed_line(&[("org.ppsspp.ppsspp".into(), "PPSSPP".into())]);
        assert!(with.contains("PPSSPP") && with.contains("Runs on"), "{with}");
        let without = closed_line(&[]);
        assert!(without.contains("no emulator app") && !without.contains("can play it"), "{without}");
        for lang in pocket_ui::i18n::Lang::ALL.into_iter().filter(|l| l.complete()) {
            for line in [&with, &without] {
                let shown = pocket_ui::i18n::tr_in(lang, line);
                assert!(lang == pocket_ui::i18n::Lang::En || shown != *line, "{lang:?} has no translation of {line:?}");
            }
        }
    }

    /// Under each row Settings says what it does. On Android no line names what the row does not have there: the setup has no Wi-Fi
    /// step, About no network, Add games no file sharing, Extras no PortMaster. Linux keeps its lines.
    #[test]
    fn android_s_row_lines_name_nothing_it_does_not_have() {
        let banned = ["Wi-Fi", "WLAN", "PortMaster", "network", "Netzwerk", "file sharing", "Dateifreigabe", "SD card", "SD-Karte", "EmulationStation", "fan", "Lüfter"];
        for i in (0..SETTINGS_GROUPS.len()).flat_map(|g| rows_in(g, true, false, true)).chain(advanced_rows_in(true, false, true)) {
            let line = row_line_in(i, true);
            for lang in pocket_ui::i18n::Lang::ALL {
                let text = pocket_ui::i18n::tr_in(lang, line);
                for word in banned {
                    assert!(!text.contains(word), "{lang:?} {}: {text:?} names {word}, which Android does not have", SETTINGS[i].0);
                }
            }
        }
        // Android hides SD-card Storage and exposes Hidden games directly under Games with its own plain description.
        let hidden = SETTINGS.iter().position(|s| matches!(s.1, Opens::HiddenGames)).unwrap();
        let storage = SETTINGS.iter().position(|s| matches!(s.1, Opens::Storage)).unwrap();
        assert_eq!(pocket_ui::storage_page::ANDROID_ROWS, [pocket_ui::storage_page::Row::Hidden]);
        let line = row_line_in(hidden, true);
        assert!(line.contains("hid") && !line.contains("space"), "{line}");
        assert!(row_line_in(storage, false).contains("SD card"), "Linux's Storage counts the card");
        let first = SETTINGS.iter().position(|s| matches!(s.1, Opens::FirstStart)).unwrap();
        assert!(row_line_in(first, false).contains("Wi-Fi"), "Linux's setup has the Wi-Fi step");
    }

    /// The Tour's and the first start's cards follow the same list: no card for what Android has no switch for.
    #[test]
    fn android_s_cards_are_the_features_it_has() {
        use pocket_ui::features::available_in;
        let ids: Vec<&str> = available_in(true, false, true).map(|(_, f)| f.id).collect();
        for gone in ["quit_without_saving", "pixel_path", "pixel_path_live", "run_ahead", "haptics", "leds", "sync", "tailscale", "tools", "perf_fan"] {
            assert!(!ids.contains(&gone), "the card {gone} on Android");
        }
        let linux: Vec<&str> = available_in(true, false, false).map(|(_, f)| f.id).collect();
        for kept in ["quit_without_saving", "pixel_path", "run_ahead"] {
            assert!(linux.contains(&kept), "the card {kept} stays on Linux");
        }
    }

    /// Style sits right above Theme, both styles share the exact same 16 themes in identical order, switching Style
    /// preserves the active Theme, and Theme's help line names colours plus all five rooms.
    #[test]
    fn the_theme_row_names_the_rooms_in_every_style() {
        use pocket_ui::font_style::{for_this_thread, FontStyle, RetroLetters};
        let style_idx = (0..SETTINGS.len()).find(|i| matches!(SETTINGS[*i].1, Opens::Font)).unwrap();
        let theme = (0..SETTINGS.len()).find(|i| matches!(SETTINGS[*i].1, Opens::Colours)).unwrap();
        assert_eq!(SETTINGS[style_idx].0, "Style");
        assert_eq!(SETTINGS[theme].0, "Theme");
        assert_eq!(style_idx + 1, theme, "Style must sit directly above Theme in Settings › Look");
        let barlow = {
            let _s = for_this_thread(FontStyle::Barlow, RetroLetters::Departure);
            row_line_in(theme, false)
        };
        let retro = {
            let _s = for_this_thread(FontStyle::Retro, RetroLetters::Departure);
            row_line_in(theme, false)
        };
        assert_eq!(retro, barlow);
        assert!(
            ["colours", "Night Express", "Firefly", "80s", "90s", "2000s"].iter().all(|w| retro.contains(w)) && !retro.contains("Barlow"),
            "{retro}"
        );
        // Stepping through Theme yields the exact same 16 labels in identical order under both Barlow and Retro.
        let walk = |style: FontStyle| {
            let _s = for_this_thread(style, RetroLetters::Departure);
            let mut c = pocket_ui::palette::Colours::Cocoa;
            let mut seen = Vec::new();
            for _ in 0..pocket_ui::palette::Colours::ALL.len() {
                seen.push(c.label());
                c = c.step(true);
            }
            seen
        };
        let expected = ["Cocoa", "Pea", "OLED Black", "Indigo Cube", "Grey Brick", "Green X", "Blue Station", "Rose", "Berry", "Lagoon", "Honey", "80s", "90s", "2000s", "Firefly", "Night Express"];
        assert_eq!(walk(FontStyle::Barlow), expected);
        assert_eq!(walk(FontStyle::Retro), expected);
        // Switching Style between Barlow and Retro preserves the active Theme label (run in a dedicated thread so
        // process-wide style is untouched, using thread-local override).
        let before = pocket_ui::palette::colours();
        for chosen in pocket_ui::palette::Colours::ALL {
            pocket_ui::palette::set_colours(chosen);
            let barlow_label = {
                let _s = for_this_thread(FontStyle::Barlow, RetroLetters::Departure);
                colours_label()
            };
            let retro_label = {
                let _s = for_this_thread(FontStyle::Retro, RetroLetters::Departure);
                colours_label()
            };
            assert_eq!(barlow_label, chosen.label());
            assert_eq!(retro_label, chosen.label());
        }
        pocket_ui::palette::set_colours(before);
    }

    #[test]
    fn every_switch_without_a_page_changes_what_the_sounds_compare() {
        let h = std::thread::spawn(|| {
            use pocket_ui::settings::Appearance;
            let layout = pocket_ui::button_layout::ButtonLayout::Nintendo;
            let base = Switches::now(Appearance::Dark, layout);
            pocket_ui::palette::set_colours(pocket_ui::palette::colours().step(true));
            let coloured = Switches::now(Appearance::Dark, layout);
            assert_ne!(coloured, base, "Theme");
            let f = pocket_ui::font_style::get();
            pocket_ui::font_style::set(f.next());
            let font = Switches::now(Appearance::Dark, layout);
            assert_ne!(font, coloured, "Font");
            assert_eq!(font.colours, coloured.colours, "switching Style preserves the chosen Theme");
            let m = pocket_ui::motion::level();
            pocket_ui::motion::set_level(m.next());
            assert_ne!(Switches::now(Appearance::Dark, layout), font, "Motion");
            assert_ne!(Switches::now(Appearance::Light, layout), Switches::now(Appearance::Dark, layout), "Appearance");
            assert_ne!(Switches::now(Appearance::Dark, layout.toggled()), Switches::now(Appearance::Dark, layout), "Button layout");
            let before = Switches::now(Appearance::Dark, layout);
            pocket_ui::button_prompts::set(pocket_ui::button_prompts::get().step(true));
            assert_ne!(Switches::now(Appearance::Dark, layout), before, "Button symbols");
            pocket_ui::font_style::set(f);
            pocket_ui::motion::set_level(m);
            pocket_ui::palette::set_colours(base.colours);
        });
        h.join().unwrap();
    }

    #[test]
    fn moving_stays_in_the_category_and_goes_round_at_its_ends() {
        let r = rows(category("Connections"));
        let first = SettingsPage::List(r[0]);
        let last = SettingsPage::List(*r.last().unwrap());
        assert_eq!(groups_input(SettingsPage::List(r[1]), Button::Up), Some(first), "Up moves a row up");
        assert_eq!(groups_input(last, Button::Down), Some(first), "Down on the last row: the category's first");
        // Left/Right are the row's own (a switch changes); here they move nothing.
        assert_eq!(groups_input(first, Button::Right), Some(first));
    }

    /// Package 2 of the tree (SETTINGS-IA-DECISION): START shows rows at once, L1/R1 go through the categories and round at
    /// the ends, each arriving on its category's first row, and B leaves Settings for the shelf in one press (it took two).
    /// On every profile: a Linux handheld, one without sticks, NextUI's Brick card, Android's handheld view.
    #[test]
    fn l1_and_r1_reach_every_category_and_b_closes_settings() {
        let next = |shown: &[usize], g: usize| group_after(shown, g, 1);
        for (sticks, nextui_owned, android) in [(true, false, false), (false, false, false), (true, true, false), (true, false, true)] {
            let shown: Vec<usize> = (0..SHOWN).filter(|g| !rows_in(*g, sticks, nextui_owned, android).is_empty()).collect();
            let mut g = shown[0];
            let mut seen = vec![g];
            for _ in 1..shown.len() {
                g = next(&shown, g);
                seen.push(g);
            }
            assert_eq!(seen, shown, "R1 visits every category once, in order ({sticks} {nextui_owned} {android})");
            assert_eq!(next(&shown, g), shown[0], "R1 on the last: the first again");
            assert_eq!(group_after(&shown, shown[0], -1), *shown.last().unwrap(), "L1 on the first: the last");
        }
        assert_eq!(first_group_in(true), category("Look"), "Android starts on Look");
        assert_eq!(first_group_in(false), category("Look"), "Linux starts on Look");
        // On this machine, through the input itself: R1 from the start (Look), all the way round, B out.
        let start = SettingsPage::List(first_row());
        assert_eq!(group_of(first_row()), first_group());
        let shown = shown_groups();
        let pos = shown.iter().position(|g| *g == first_group()).unwrap();
        let mut rotated = shown.clone();
        rotated.rotate_left(pos);
        let mut page = start;
        let mut visited = Vec::new();
        for _ in 0..shown.len() {
            let SettingsPage::List(row) = page else { panic!("{page:?}") };
            assert_eq!(rows(group_of(row)).first(), Some(&row), "a category opens on its first row");
            visited.push(group_of(row));
            page = groups_input(page, Button::R1).unwrap();
        }
        assert_eq!(visited, rotated);
        assert_eq!(page, start, "round again to the start");
        assert_eq!(groups_input(groups_input(start, Button::L1).unwrap(), Button::R1), Some(start));
        assert_eq!(groups_input(SettingsPage::List(first_row() + 1), CANCEL), None, "B in a list: out of Settings");
    }

    /// A hand test of 0.5 (15.11.): L1/R1 as the only way between the categories is "meh" on a simple handheld. The
    /// tab pattern of console and TV settings: Up on a category's first row puts the focus on the row of symbols at the top;
    /// there Left/Right (and L1/R1) go to the previous/next category at once, round at the ends, the rows under it showing
    /// that category; Down or A goes back into the rows, on the first; Up stays; B leaves Settings as from the rows.
    #[test]
    fn up_on_the_first_row_reaches_the_categories_and_left_right_switch_them() {
        let start = SettingsPage::List(first_row());
        let bar = groups_input(start, Button::Up).unwrap();
        assert_eq!(bar, SettingsPage::Tabs(first_row()), "Up on the first row: the categories at the top");
        assert_eq!(groups_input(bar, Button::Up), Some(bar), "Up on the categories: stays");
        assert_eq!(groups_input(bar, Button::Down), Some(start), "Down: back to the first row");
        assert_eq!(groups_input(bar, CONFIRM), Some(start), "A: into the rows, on the first");
        assert_eq!(groups_input(bar, CANCEL), None, "B on the categories: out of Settings");
        let shown = shown_groups();
        let pos = shown.iter().position(|g| *g == first_group()).unwrap();
        let mut rotated = shown.clone();
        rotated.rotate_left(pos);
        let mut page = bar;
        let mut visited = Vec::new();
        for _ in 0..shown.len() {
            let SettingsPage::Tabs(row) = page else { panic!("Right left the categories: {page:?}") };
            assert_eq!(rows(group_of(row)).first(), Some(&row), "the rows under it are the category's, from its first");
            visited.push(group_of(row));
            page = groups_input(page, Button::Right).unwrap();
        }
        assert_eq!(visited, rotated, "Right visits every category once, in order");
        assert_eq!(page, bar, "and comes round to the first");
        assert_eq!(groups_input(groups_input(bar, Button::Left).unwrap(), Button::Right), Some(bar), "Left is Right's way back");
        assert_eq!(groups_input(bar, Button::R1), groups_input(bar, Button::Right), "R1 there is Right");
        assert_eq!(groups_input(bar, Button::L1), groups_input(bar, Button::Left), "L1 there is Left");
        let look = SettingsPage::Tabs(rows(category("Look"))[0]);
        let SettingsPage::List(row) = groups_input(look, Button::Down).unwrap() else { panic!() };
        assert_eq!(group_of(row), category("Look"), "Down goes into the category chosen up there");
    }

    /// The header fits on one line exactly when its parts and the gaps do; otherwise the slim line under the title takes it.
    #[test]
    fn the_header_takes_a_line_of_its_own_only_when_it_does_not_fit() {
        let (cap, symbols) = (CAP_W, 7 * SYM + 6 * SYM_GAP);
        let need = 2 * cap + 2 * 16 + symbols + 12 + 300;
        assert!(header_fits(cap, symbols, 300, need));
        assert!(!header_fits(cap, symbols, 300, need - 1));
    }


    /// Android's Connections holds Web companion alone (Look stays the first tab), Android extras sits in top-level System beside
    /// Home app, and Pocket Sync is in System on both Linux and Android while Linux Connections stays intact.
    #[test]
    fn android_connections_holds_web_companion_and_keeps_extras_and_pocket_sync_in_system() {
        let connections = category("Connections");
        let look = category("Look");
        let system = category("System");

        let android_groups = shown_groups_in(true, false, true);
        assert!(android_groups.contains(&connections), "Android shows Connections for Web companion: {android_groups:?}");
        assert_eq!(first_group_in(true), look, "START opens on Look on Android");

        let android_system: Vec<&str> = rows_in(system, true, false, true).iter().map(|i| SETTINGS[*i].0).collect();
        assert_eq!(
            android_system,
            ["Updates", "Language", "Home app", app_android_extras::SETTINGS_NAME, "Save backup", "Artwork storage", crate::app_media::NAME, app_pocket_sync::SETTINGS_NAME, "Advanced"],
            "Android System holds Android extras beside Home app, Save backup and Artwork storage together, without Storage"
        );
        let android_adv: Vec<&str> = advanced_rows_in(true, false, true).iter().map(|i| SETTINGS[*i].0).collect();
        assert!(!android_adv.contains(&app_android_extras::SETTINGS_NAME), "Android extras is no longer buried in Advanced: {android_adv:?}");

        let extras_row = settings_row(app_android_extras::SETTINGS_NAME);
        assert_eq!(group_of(extras_row), system);
        assert!(!is_advanced(extras_row));
        assert_eq!(settings_back(app_android_extras::SETTINGS_NAME), SettingsPage::List(extras_row), "B from Android extras returns to System");

        let sync_row = settings_row(app_pocket_sync::SETTINGS_NAME);
        assert_eq!(group_of(sync_row), system);
        assert!(!is_advanced(sync_row));
        assert_eq!(settings_back(app_pocket_sync::SETTINGS_NAME), SettingsPage::List(sync_row), "B from Pocket Sync returns to System");

        let linux_groups = shown_groups_in(true, false, false);
        assert!(linux_groups.contains(&connections), "Linux keeps Connections tab");
        let linux_connections: Vec<&str> = rows_in(connections, true, false, false).iter().map(|i| SETTINGS[*i].0).collect();
        assert_eq!(
            linux_connections,
            ["Wi-Fi", "Bluetooth", app_web::SETTINGS_NAME, "Remote access (SSH)", "Tailscale", "Syncthing", app_moonlight::SETTINGS_NAME]
        );
        let linux_system: Vec<&str> = rows_in(system, true, false, false).iter().map(|i| SETTINGS[*i].0).collect();
        assert!(linux_system.contains(&app_pocket_sync::SETTINGS_NAME), "Linux keeps Pocket Sync in System: {linux_system:?}");
        assert!(!linux_system.contains(&app_android_extras::SETTINGS_NAME), "Linux hides Android extras: {linux_system:?}");
        let linux_adv: Vec<&str> = advanced_rows_in(true, false, false).iter().map(|i| SETTINGS[*i].0).collect();
        assert!(!linux_adv.contains(&app_android_extras::SETTINGS_NAME), "Linux hides Android extras in Advanced too: {linux_adv:?}");
    }

    /// A stranger looks for volume, brightness and BIOS in Settings (daily-use walk): "Sounds 70%" looked like the game
    /// volume, and nothing named BIOS. The lines say where those really are.
    #[test]
    fn beginners_find_volume_brightness_and_bios_from_settings() {
        let line = |name: &str| SETTINGS.iter().find(|r| r.0 == name).unwrap().2;
        // Settings v2: Volume and Brightness are rows of their own, in Screen & sound, and the menus' clicks say what they are.
        let screen = category(super::super::SCREEN_SOUND_CATEGORY);
        for name in ["Brightness", "Volume"] {
            assert_eq!(group_of(settings_row(name)), screen, "{name} is a row of Screen & sound");
            assert!(line(name).contains("quick settings"), "{}", line(name));
        }
        assert!(!SETTINGS.iter().any(|r| r.0 == "Sounds"), "no row \"Sounds\" that reads like the volume");
        assert!(line("Menu sounds").contains("menus"), "{}", line("Menu sounds"));
        assert!(line("Add games").contains("BIOS"), "{}", line("Add games"));
        // Pixel Path is the enthusiasts' (0.4): the row everyone reads names what everyone gets.
        assert!(line("Over the game").contains("frame rate") && !line("Over the game").contains("Pixel Path"), "{}", line("Over the game"));
    }

    /// Reorganizing rows out of Advanced changes no storage schema: pre-existing settings.json, shelf_space.json,
    /// controllers.json and RomM catalog files load and round-trip with identical values and keys.
    #[test]
    fn moving_rows_out_of_advanced_keeps_saved_configs_100_percent_compatible() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();

        // Saved settings.json with values for every moved row (Emulators/Playing, Photos of big moments, Controls/Buttons).
        let legacy_settings = serde_json::json!({
            "onboarded": true,
            "moment_photos": true,
            "forget_where_quit": true,
            "where_was_i": true,
            "boot_screen": true,
            "button_layout": "xbox",
            "hidden_systems": ["ports"]
        });
        std::fs::write(data.join("settings.json"), legacy_settings.to_string()).unwrap();
        let loaded = pocket_ui::settings::Settings::load(data);
        assert!(loaded.onboarded && loaded.moment_photos && loaded.forget_where_quit && loaded.where_was_i && loaded.boot_screen);
        assert_eq!(loaded.button_layout, pocket_ui::button_layout::ButtonLayout::Xbox);
        assert_eq!(loaded.hidden_systems, vec!["ports".to_string()]);
        loaded.save(data);
        let roundtrip: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(data.join("settings.json")).unwrap()).unwrap();
        for key in ["onboarded", "moment_photos", "forget_where_quit", "where_was_i", "boot_screen", "button_layout", "hidden_systems"] {
            assert_eq!(roundtrip[key], legacy_settings[key], "settings.json key {key} must stay identical");
        }

        // Saved shelf_space.json keeps limit and shelf entries untouched.
        let legacy_space = serde_json::json!({
            "limit": 10,
            "shelf": ["/roms/gba/Minish Cap.gba", "/roms/snes/Chrono Trigger.sfc"]
        });
        std::fs::write(data.join("shelf_space.json"), legacy_space.to_string()).unwrap();
        let space = pocket_ui::shelf_space::ShelfSpace::load(data);
        assert_eq!(space.limit, Some(10));
        assert_eq!(space.shelf.len(), 2);
        space.save(data);
        let space_rt: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(data.join("shelf_space.json")).unwrap()).unwrap();
        assert_eq!(space_rt, legacy_space);

        // Saved controllers.json keeps per-controller remaps untouched.
        let mut layout = pocket_ui::pad::bindings::Layout::default();
        layout.assign(pocket_ui::pad::Button::South, pocket_ui::pad::Button::East);
        pocket_ui::pad::bindings::save_layout(data, "bt:aa:bb:cc:dd:ee:ff", layout).unwrap();
        let profiles_rt = pocket_ui::pad::bindings::Profiles::load(data);
        assert_eq!(
            profiles_rt.layout("bt:aa:bb:cc:dd:ee:ff").role(pocket_ui::pad::Button::South),
            pocket_ui::pad::Button::East
        );

        // Android Hidden games and Linux Storage both return B to their owning category and row.
        assert_eq!(
            settings_back(super::super::app_storage::storage_back_name(true)),
            SettingsPage::List(settings_row(super::super::app_storage::HIDDEN_GAMES_NAME)),
            "Android Hidden games returns to Games › Hidden games"
        );
        assert_eq!(group_of(settings_row(super::super::app_storage::HIDDEN_GAMES_NAME)), category("Games"));
        assert_eq!(
            settings_back(super::super::app_storage::storage_back_name(false)),
            SettingsPage::List(settings_row("Storage")),
            "Linux Storage returns to System › Storage"
        );
        assert_eq!(group_of(settings_row("Storage")), category("System"));
    }
}

/// The rows the TrimUI Brick leaves out beside what NextUI owns (docs/TRIMUI-BRICK.md): everything that needs a
/// compositor effect (night light, the picture over the game, screenshots; screen frames only while the bridge has no GPU path, `brick_picture`), ROCKNIX (From EmulationStation, Sleep & power
/// through systemd, PC streaming), or a network state this system does not give pocket-ui (Wi-Fi is NextUI's): the starter pack,
/// pictures & extras, the web companion, RetroAchievements. A row that does nothing is worse than none. The Smart Pro has sticks, so `hides` keeps its lights row: it has nothing of ours to light or assign there (`brick_profile::lights_page`).
#[cfg(feature = "brick")]
fn brick_hides(opens: Opens) -> bool {
    pocket_ui::device::brick() && (brick_hides_with(opens, pocket_ui::brick_profile::standalone()) || matches!(opens, Opens::Leds) && !pocket_ui::brick_profile::lights_page())
}

/// The Brick's own card has these of what NextUI's card leaves out: the one list `device::brick_standalone_keeps` (Wi-Fi, Remote
/// access, Bluetooth, Time, Tailscale, Updates, Sync, Kids mode, the fan page), shared with the Tour cards so the two cannot drift
/// apart again (29.11.: Time was on the card's Tour list but not in its Settings). The other firmware-owned rows stay out.
#[cfg(feature = "brick")]
fn brick_keeps(opens: Opens) -> bool {
    pocket_ui::device::brick() && brick_keeps_with(opens, pocket_ui::brick_profile::standalone())
}

#[cfg(feature = "brick")]
fn brick_keeps_with(opens: Opens, standalone: bool) -> bool {
    device_key(opens).is_some_and(|k| pocket_ui::device::brick_standalone_keeps(k, standalone))
}

/// `brick_hides` on a Brick, with NextUI's card or `standalone` (its own card has Wi-Fi of its own, so the pictures row stays: the
/// automatic cover fetch is on by default there, and this is where it is switched off or box art only is chosen).
#[cfg(feature = "brick")]
fn brick_hides_with(opens: Opens, standalone: bool) -> bool {
    if matches!(opens, Opens::Frames) && pocket_ui::brick_profile::picture_rows_out() {
        return true;
    }
    !(standalone && matches!(opens, Opens::Setup(Only::Extras | Only::Games) | Opens::SleepPower | Opens::NightLight | Opens::Achievements | Opens::OverGame | Opens::Screenshots | Opens::Web))
        && matches!(
            opens,
            Opens::NightLight
                | Opens::DockMode
                | Opens::OverGame
                | Opens::Screenshots
                | Opens::Web
                | Opens::Gamelist
                | Opens::SleepPower
                | Opens::PcStreaming
                | Opens::Achievements
                | Opens::Setup(Only::Extras | Only::Games)
        )
}

#[cfg(all(test, feature = "brick"))]
mod brick_standalone_tests {
    use super::*;


    /// A standalone boot (2026-11-03): no covers appeared. The pictures row (Settings > Games > Box art & downloads) is the one place the
    /// automatic fetch is switched off, so on the card without NextUI it stays reachable and the fetch is on until chosen off.
    #[test]
    fn the_standalone_card_keeps_the_pictures_row_and_fetches_by_default() {
        let extras = Opens::Setup(Only::Extras);
        assert!(brick_hides_with(extras, false), "with NextUI's card the pictures row stays out");
        assert!(!brick_hides_with(extras, true), "the standalone card keeps it");
        for still_hidden in [Opens::PcStreaming] {
            assert!(brick_hides_with(still_hidden, true));
        }
        let games = Opens::Setup(Only::Games);
        assert!(brick_hides_with(games, false), "NextUI's card has its own way to add games");
        assert!(!brick_hides_with(games, true), "the standalone card shows Add games (phone page, file sharing)");
        for (n, kept) in [Opens::SleepPower, Opens::NightLight, Opens::Achievements].into_iter().enumerate() {
            assert!(brick_hides_with(kept, false), "with NextUI's card page {n} stays out");
            assert!(!brick_hides_with(kept, true), "the standalone card keeps page {n}");
        }
        let fresh = pocket_ui::settings::Settings::default();
        assert!(!fresh.art_off, "nothing is switched off on a new card");
        assert_eq!(pocket_ui::settings::Art::from_flags(fresh.box_art_only, fresh.art_off), pocket_ui::settings::Art::Pictures);
    }

    /// The starter pack on the Brick's own card: every system it holds games for is a folder the card's shelf reads, so a game
    /// that is added shows up (the download goes to the shelf's folder, the work folder is in the data dir on the card).
    #[test]
    fn the_starter_pack_only_asks_for_systems_the_cards_shelf_has() {
        let cfg = include_str!("../deploy/brick/es_systems.cfg");
        let games = pocket_ui::starter::games();
        assert!(!games.is_empty());
        for g in games {
            assert!(cfg.contains(&format!("<name>{}</name>", g.system)), "{} ({}) has no shelf on the card", g.title, g.system);
        }
    }

    /// docs/TRIMUI-BRICK-MORE.md: Kids mode, the screenshots gallery, the web companion and Over the game are pocket-ui's own and
    /// need nothing of NextUI; the standalone card shows them, NextUI's card keeps them out.
    #[test]
    fn the_standalone_card_shows_kids_screenshots_web_and_over_the_game() {
        for (name, opens) in [("Screenshots", Opens::Screenshots), ("Web companion", Opens::Web), ("Over the game", Opens::OverGame)] {
            assert!(!brick_hides_with(opens, true), "{name} on the card");
            assert!(brick_hides_with(opens, false), "{name} with NextUI's card");
        }
        assert!(brick_keeps_with(Opens::Kids, true) && !brick_keeps_with(Opens::Kids, false));
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "settings_visibility_snapshot.rs"]
mod visibility_snapshot;
