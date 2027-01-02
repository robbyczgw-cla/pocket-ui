//! The TrimUI Brick under NextUI, as one place to change (docs/TRIMUI-BRICK.md). A DRAFT from files read off the
//! device (2026-11-02, read only) and Knulli's `es_input.cfg`; the kit's `read` and `input` stages must still confirm
//! every line marked CONFIRM. A wrong value is a one-line change here.

use std::path::Path;

pub const NAME: &str = "TrimUI Brick";
/// What the device says about itself in the log and the report.
pub const REPORTED: &str = "TrimUI Brick (NextUI)";
/// fb0 as read on the device: 1024x768, 32 bits per pixel (`fb0/virtual_size` is 1024x16384: pages to flip through).
/// Confirmed 2026-11-02: the shown page is `fb0/pan`; `pocket-fb` follows the kernel's `yoffset` and the read-back matches the picture.
pub const SCREEN: (u32, u32) = (1024, 768);

/// The built-in pad as the kernel names it (`/proc/bus/input/devices`; trimui_inputd makes it from the keys).
pub const PAD: &str = "TRIMUI Player1";

/// Which TrimUI handheld of the A133P family this is: the `brick` build and its card run on all three (docs/TRIMUI-SMART-PRO.md).
/// Everything the three share (the firmware, the card, NextUI's way, 1 GB, no fan, no touch) is `device::brick()`; what differs is here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Board {
    /// The TrimUI Brick: 3.2" 1024x768, no sticks, F1 and F2 beside the screen, the mute slider, the lights `brick_hw` drives.
    Brick,
    /// The TrimUI Smart Pro: 4.96" 1280x720, two sticks (317/318 reserved for L3/R3), no F keys, no slider. Not played on by the project
    /// (no device); its lights are a ring around each stick that nobody has mapped, so they stay dark (`leds`).
    SmartPro,
    /// 3.95" 1024x768, two clickable sticks and separate F1/F2. Public-source profile, no project hardware.
    BrickPro,
    /// TrimUI Smart Pro S (TG5050, Allwinner A523, Mali-G57): 4.96" 1280x720, two clickable TMR sticks,
    /// active PWM fan, side FN switch (gpio363), dedicated HOME key (KEY_HOMEPAGE), and LED rings (`l`, `r`, `m`).
    SmartProS,
}

impl Board {
    pub const ALL: [Board; 4] = [Board::Brick, Board::SmartPro, Board::BrickPro, Board::SmartProS];

    pub fn name(self) -> &'static str {
        match self {
            Board::Brick => NAME,
            Board::SmartPro => "TrimUI Smart Pro",
            Board::BrickPro => "TrimUI Brick Pro",
            Board::SmartProS => "TrimUI Smart Pro S",
        }
    }

    /// The handheld's own word where a line calls it "the Pocket" (`i18n::brick_words`).
    pub fn word(self) -> &'static str {
        match self {
            Board::Brick => "Brick",
            Board::SmartPro => "Smart Pro",
            Board::BrickPro => "Brick Pro",
            Board::SmartProS => "Smart Pro S",
        }
    }

    /// What the device says about itself in the log and the report.
    pub fn reported(self) -> &'static str {
        match self {
            Board::Brick => REPORTED,
            Board::SmartPro => "TrimUI Smart Pro (NextUI)",
            Board::BrickPro => "TrimUI Brick Pro (experimental)",
            Board::SmartProS => "TrimUI Smart Pro S (experimental)",
        }
    }

    /// `POCKETUI_DEVICE`'s name (start.sh sets it after `board` in deploy/brick/start.sh).
    pub fn key(self) -> &'static str {
        match self {
            Board::Brick => "brick",
            Board::SmartPro => "smartpro",
            Board::BrickPro => "brickpro",
            Board::SmartProS => "smartpros",
        }
    }

    pub fn by_key(key: &str) -> Option<Board> {
        Board::ALL.into_iter().find(|b| b.key().eq_ignore_ascii_case(key.trim()))
    }

    /// The screen as fb0 has it. The Smart Pro and Smart Pro S are 1280x720 landscape.
    pub fn screen(self) -> (u32, u32) {
        match self {
            Board::Brick | Board::BrickPro => SCREEN,
            Board::SmartPro | Board::SmartProS => SMART_PRO_SCREEN,
        }
    }

    /// Two analog sticks (and their presses, L3 and R3).
    pub fn sticks(self) -> bool {
        matches!(self, Board::SmartPro | Board::BrickPro | Board::SmartProS)
    }

    /// Separate F keys: Brick uses 317/318, Brick Pro uses KEY_F1/KEY_F2 (59/60). Stick presses are never F keys.
    pub fn fkeys(self) -> bool {
        matches!(self, Board::Brick | Board::BrickPro)
    }

    /// Physical side FN switch: Brick and Brick Pro (`gpio243`), and Smart Pro S (`gpio363`).
    /// Smart Pro uses gpio243 differently, so it stays disabled there.
    pub fn slider(self) -> bool {
        matches!(self, Board::Brick | Board::BrickPro | Board::SmartProS)
    }

    /// GPIO number for the side FN switch, if this board has one.
    pub fn slider_gpio(self) -> Option<u32> {
        match self {
            Board::Brick | Board::BrickPro => Some(243),
            Board::SmartProS => Some(363),
            Board::SmartPro => None,
        }
    }

    /// Active cooling fan: only the Smart Pro S (Allwinner A523) carries a PWM fan (`cooling_device0`).
    pub fn has_fan(self) -> bool {
        self == Board::SmartProS
    }

    /// PowerVR GE8300 GPU (A133P boards). Smart Pro S uses Mali-G57 MC1 and does not need PowerVR workarounds.
    pub fn is_powervr(self) -> bool {
        self != Board::SmartProS
    }

    /// Lights pocket-ui drives (`brick_hw`'s zones). The Brick's were read on the Brick. The Brick Pro's (stick rings `lr`, shoulders
    /// `rear`, top bar `m`, `f1`, `f2`, each group with its own `max_scale*`) and the Smart Pro S's (`l`, `r`, `m` with `max_scale`
    /// and `enable`) use one colour and brightness for all zones, no light one by one (`each_light`).
    /// The Smart Pro's rings stay dark until mapped.
    pub fn leds(self) -> bool {
        matches!(self, Board::Brick | Board::BrickPro | Board::SmartProS)
    }

    /// Settings › Lights & buttons › Each light: the Brick's five lights, read on the Brick. Not on the Brick Pro, whose lights
    /// nobody of ours has seen one by one.
    pub fn each_light(self) -> bool {
        self == Board::Brick
    }

    /// The small type a step larger (`type_scale::brick_base`): the Brick's panel is 400 ppi (15.75 px a mm). The Smart Pro's
    /// 4.96" at 1280x720 is about 296 ppi (11.7 px a mm): the design's Body 28 is 2.4 mm there, larger than the Brick's 31 (2.0 mm),
    /// so it keeps the design's sizes. The Brick Pro is 1280 / 3.95 = 324 ppi; Body 28 is 2.2 mm there, also the design's sizes.
    pub fn larger_small_type(self) -> bool {
        self == Board::Brick
    }

    /// The panel's diagonal in inches (`device::Model::panel_inches`, `type_scale::density_for`): the Brick 3.2", the
    /// Smart Pro and Smart Pro S 4.96", the Brick Pro 3.95".
    pub fn inches(self) -> f32 {
        match self {
            Board::Brick => 3.2,
            Board::SmartPro | Board::SmartProS => 4.96,
            Board::BrickPro => 3.95,
        }
    }

    /// The project has played on it (the first start doesn't call it untested; About says no "(experimental)").
    pub fn played_on(self) -> bool {
        self == Board::Brick
    }

    pub fn experimental(self) -> bool {
        !self.played_on()
    }
}

/// Settings › Controls › Lights & buttons (the lights, F1 and F2, the mute slider): only where one of them is ours to drive.
pub fn lights_page() -> bool {
    board().is_some_and(|b| b.leds() || b.fkeys() || b.slider())
}

/// F1 and F2 on this device (`Board::fkeys`).
pub fn fkeys() -> bool {
    board().is_some_and(Board::fkeys)
}

/// What a report (Settings › System › About › Report a problem) adds on a board the project has not played on (the Smart Pro):
/// the input devices as the kernel lists them (`input_devices`, the file below the report's root) and the end of the card's
/// `boot.log` (which board start.sh found, the GPU's answer). Nothing on the Brick, whose reports stay as they were.
pub fn report_section(input_devices: &Path) -> String {
    let card = std::env::var_os("POCKETUI_BRICK_CARD").map(std::path::PathBuf::from);
    report_section_for(board(), input_devices, card.as_deref())
}

fn report_section_for(board: Option<Board>, input_devices: &Path, card: Option<&Path>) -> String {
    if !board.is_some_and(Board::experimental) {
        return String::new();
    }
    let devices = std::fs::read_to_string(input_devices).unwrap_or_else(|_| "(missing)\n".into());
    let boot = card.and_then(|d| std::fs::read_to_string(d.join("logs/boot.log")).ok());
    let boot = boot.map_or_else(|| "(missing)\n".to_string(), |t| {
        let lines: Vec<&str> = t.lines().collect();
        lines[lines.len().saturating_sub(60)..].join("\n") + "\n"
    });
    format!("\n[input_devices]\n{devices}\n[boot_log]\n{boot}")
}

/// The Smart Pro's screen: 1280x720 (16:9), landscape as fb0 gives it.
pub const SMART_PRO_SCREEN: (u32, u32) = (1280, 720);

/// This device's board, when it is one of the family.
pub fn board() -> Option<Board> {
    match crate::device::current().model {
        Some(crate::device::Model::Brick(b)) => Some(b),
        _ => None,
    }
}

/// The board, read below `root` (`/` on the device) when start.sh did not say (`POCKETUI_DEVICE`; NextUI's pak, the kit). By the
/// Pro identity and stick bus first, then fb0 and the older MainUI names. Unknown firmware retains the Brick fallback;
/// the input decoder requires a verified plain-Brick identity before allowing thumb codes to become F-key shortcuts.
pub fn board_at(root: &Path) -> Board {
    let (identity, bytes) = identity_at(root);
    if let Some(b @ (Board::SmartProS | Board::BrickPro)) = identity { return b; }
    let fb = std::fs::read_to_string(root.join("sys/class/graphics/fb0/virtual_size")).unwrap_or_default();
    board_from(&fb, || bytes)
}

static LEGACY_FKEYS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

// The real Brick also advertises dummy X/Y/RX/RY axes and KEY_F1/F2: capability bitmaps cannot prove sticks.
// Only a verified plain Brick may turn thumb codes into destructive F-key shortcuts. Pro evidence wins even
// over an old POCKETUI_DEVICE=brick override; an unknown identity remains safe.
pub(crate) fn legacy_input_fkeys() -> bool {
    legacy_input_fkeys_cached(&LEGACY_FKEYS, board(), Path::new("/"))
}

fn legacy_input_fkeys_cached(slot: &std::sync::OnceLock<bool>, board: Option<Board>, root: &Path) -> bool {
    *slot.get_or_init(|| legacy_input_fkeys_at(board, root))
}

fn legacy_input_fkeys_at(board: Option<Board>, root: &Path) -> bool {
    board == Some(Board::Brick) && identity_at(root).0 == Some(Board::Brick)
}

fn identity_at(root: &Path) -> (Option<Board>, Vec<u8>) {
    const ID_FILES: [&str; 5] = [
        "etc/model",
        "proc/device-tree/model",
        "proc/device-tree/compatible",
        "sys/firmware/devicetree/base/model",
        "sys/firmware/devicetree/base/compatible",
    ];
    let mut id_blobs: Vec<Vec<u8>> = Vec::with_capacity(ID_FILES.len());
    for file in ID_FILES {
        let bytes = std::fs::read(root.join(file)).unwrap_or_default();
        if smartpros_identity(&bytes) { return (Some(Board::SmartProS), Vec::new()); }
        id_blobs.push(bytes);
    }
    // Check Brick Pro small identity files and stick bus before scanning MainUI.
    if root.join("dev/i2c-3").exists() { return (Some(Board::BrickPro), Vec::new()); }
    for bytes in &id_blobs {
        if brickpro_identity(bytes) { return (Some(Board::BrickPro), Vec::new()); }
    }
    let main_ui = std::fs::read(root.join("usr/trimui/bin/MainUI")).unwrap_or_default();
    if smartpros_mainui_identity(&main_ui) { return (Some(Board::SmartProS), main_ui); }
    if brickpro_identity(&main_ui) { return (Some(Board::BrickPro), main_ui); }
    let brick = main_ui.split(|b| *b == 0 || *b == b'\n').any(|s| s.eq_ignore_ascii_case(b"Trimui Brick"));
    (brick.then_some(Board::Brick), main_ui)
}

fn smartpros_identity(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    smartpros_common_identity(&text)
        || text.split(|c: char| !c.is_ascii_alphanumeric()).any(|s| s == "a523")
}

fn smartpros_mainui_identity(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    smartpros_common_identity(&text)
}

fn smartpros_common_identity(text: &str) -> bool {
    text.contains("trimui smart pro s")
        || text.contains("trimui,smart-pro-s")
        || text.contains("trimui,smartpros")
        || text.contains("sun55i")
        || text.contains("allwinner,a523")
        || text.split(|c: char| !c.is_ascii_alphanumeric()).any(|s| s == "tg5050")
}

fn brickpro_identity(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    text.contains("trimui brick pro") || text.contains("trimui,brick-pro") || text.contains("trimui,brickpro")
        || text.split(|c: char| !c.is_ascii_alphanumeric()).any(|s| s == "tg4040")
}

/// `board_at` on what was read: fb0's `virtual_size` ("1280,2880") and, only when that says nothing, MainUI's bytes.
pub fn board_from(fb_virtual_size: &str, main_ui: impl FnOnce() -> Vec<u8>) -> Board {
    match fb_virtual_size.trim().split(',').next().and_then(|w| w.trim().parse::<u32>().ok()) {
        Some(w) if w == SMART_PRO_SCREEN.0 => return Board::SmartPro,
        Some(w) if w == SCREEN.0 => return Board::Brick,
        _ => {}
    }
    let bytes = main_ui();
    if bytes.windows(b"Trimui Smart Pro".len()).any(|w| w.eq_ignore_ascii_case(b"Trimui Smart Pro")) {
        Board::SmartPro
    } else {
        Board::Brick
    }
}

/// The Brick and the Brick Pro both: the stock system has `/usr/trimui/bin/MainUI`, NextUI's card has `.system`.
/// `board_at` distinguishes the profiles; the stock path alone does not identify a model.
pub fn detected(root: &Path) -> bool {
    root.join("usr/trimui/bin/MainUI").is_file() && root.join("mnt/SDCARD/.system").is_dir()
}

/// The Brick running from its own card, without NextUI (`POCKETUI_BRICK_STANDALONE=1`, set by the card's start script): the
/// Brick has Wi-Fi, and nothing else owns it, so the profile that leaves it out for the NextUI pak does not apply.
pub fn standalone() -> bool {
    std::env::var_os("POCKETUI_BRICK_STANDALONE").is_some_and(|v| !v.is_empty())
}

/// pocket-ui runs the card's own Bluetooth service (`brick-bluetooth`: BlueZ, the pairing agent, BlueALSA and the
/// headset route file), not ROCKNIX's: the standalone Brick card and BaseOS on the H700. Whether the board has a radio
/// at all is the helper's presence in the stand-in root (`system_ctl::RealHw::has_bluetooth`).
pub fn card_bluetooth() -> bool {
    crate::card_host::here_or_own_brick()
}

/// Whether the card carries an SMB server for file sharing: its `smbd` stand-in lies in the fake root (`POCKETUI_HW_ROOT`, `usr/bin/smbd`).
/// Without it no page offers file sharing (a switch that cannot work is worse than none); the phone page does not need it.
/// Looked at once: pages ask while they paint, and the card's start script puts the stand-in there before pocket-ui starts.
pub fn file_sharing() -> bool {
    static THERE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *THERE.get_or_init(|| std::env::var_os("POCKETUI_HW_ROOT").is_some_and(|r| Path::new(&r).join("usr/bin/smbd").is_file()))
}

/// A card of our own (the Brick's, BaseOS's) without an SMB server (`file_sharing`): the switch and the background keeper
/// never ask for a server that isn't there. BaseOS ships none. Pages ask `wifi::has_file_sharing`, which includes this.
pub fn sharing_missing() -> bool {
    crate::card_host::here_or_brick() && !file_sharing()
}

/// Whether evdev device `name` is the Brick's pad. **Read on the Brick with the owner (2026-11-02, `input` stage):** A 305, B 304,
/// X 308 and Y 307 (printed X reports BTN_WEST and printed Y BTN_NORTH, the H700 pad's quirk: the keys cross over here, so printed X
/// is `North` like on every other pad), L 310, R 311, Select 314, Start 315, Menu 316 (`Mode`), the D-pad as hat axes 16 and 17.
/// **L2 and R2 are not keys** (312 and 313 never come): they are analog axes, ABS_Z (code 2) and ABS_RZ (code 5), 0 to 255, which
/// `pad.rs` already reads as `Axis::L2` and `Axis::R2`. Knulli's `es_input.cfg` listed 312/313 as buttons: wrong for NextUI's pad.
pub fn is_pad(name: &str) -> bool {
    name.trim() == PAD
}

/// Dreamcast cores offered in `Runs on` on the Brick standalone card when Nodosumi is packaged beside Flycast.
pub fn dreamcast_cores_on_card(has_nodosumi: bool) -> &'static [&'static str] {
    if has_nodosumi { &["flycast", "nodosumi"] } else { &[] }
}

/// Whether `nodosumi_libretro.so` is available in the configured cores folder (`store::core_path`).
pub fn has_nodosumi_core() -> bool {
    crate::store::core_path("nodosumi").is_file()
}

/// Cards with their own libretro cores and BIOS requirements.
fn uses_card_cores() -> bool {
    crate::card_host::here_or_own_brick()
}

/// Optional cores on PaperPlane depend on the bundle installed on the card.
pub fn additional_core(system: &str) -> Option<&'static str> {
    if !uses_card_cores() {
        return None;
    }
    let baseos = crate::baseos::host();
    let card_host = crate::card_host::here();
    let installed = |core| crate::store::core_path(core).is_file();
    additional_core_for(
        system,
        card_host && matches!(system, "segacd" | "megacd" | "megacdjp") && installed("genesis_plus_gx"),
        card_host && system == "saturn" && installed("yabasanshiro"),
        baseos || (card_host && matches!(system, "mame" | "arcade") && installed("mame2003_plus")),
    )
}

#[cfg(test)]
fn additional_core_on_card(system: &str) -> Option<&'static str> {
    additional_core_for(system, false, false, false)
}

/// `has_mame2003_plus`: BaseOS ships that core; the Brick card has only FinalBurn Neo for its arcade folders.
fn additional_core_for(system: &str, has_genesis_plus_gx: bool, has_yabasanshiro: bool, has_mame2003_plus: bool) -> Option<&'static str> {
    match system {
        "fds" => Some("fceumm"),
        "sg-1000" => Some("gearsystem"),
        "segacd" | "megacd" | "megacdjp" => Some(if has_genesis_plus_gx { "genesis_plus_gx" } else { "picodrive" }),
        "sega32x" => Some("picodrive"),
        "pcenginecd" => Some("beetle_pce_fast"),
        "supergrafx" => Some("beetle_supergrafx"),
        "pokemini" => Some("pokemini"),
        "virtualboy" => Some("beetle_vb"),
        "pico-8" | "pico8" => Some("fake08"),
        "tic-80" | "tic80" => Some("tic80"),
        "nds" => Some("dsperate"),
        "pc" | "dos" => Some("dosbox_pure"),
        "pc-9800" | "pc98" => Some("np2kai"),
        "scummvm" => Some("scummvm"),
        "saturn" => Some(if has_yabasanshiro { "yabasanshiro" } else { "yabause" }),
        "amiga" | "amiga600" | "amiga1200" | "amigacd32" => Some("puae"),
        "c64" => Some("vice_x64"),
        "msx" | "msx1" | "msx2" | "msx2+" | "colecovision" => Some("bluemsx"),
        "zxspectrum" => Some("fuse"),
        "amstradcpc" => Some("cap32"),
        "atarist" => Some("hatari"),
        "mame" | "arcade" => Some(if has_mame2003_plus { "mame2003_plus" } else { "fbneo" }),
        "3do" => Some("opera"),
        "ngp" | "ngpc" => Some("beetle_ngp"),
        "wonderswan" | "wonderswancolor" => Some("beetle_wswan"),
        "pcengine" => Some("beetle_pce_fast"),
        "atarilynx" => Some("handy"),
        "atari2600" => Some("stella"),
        "atari7800" => Some("prosystem"),
        "fbn" | "fbneo" | "neogeo" | "cps1" | "cps2" | "cps3" => Some("fbneo"),
        // The 3D cores (GLES 3, no Vulkan): they draw through pocket-core's own context (`brick_gles`).
        "n64" => Some("mupen64plus_next"),
        "psp" => Some("ppsspp"),
        // An installed alternative must never silently change a game's memory cards.
        "dreamcast" => Some("flycast"),
        _ => None,
    }
}

/// Whether the Picture rows (scaling, sharpness, effect, frame, orientation) stay out: on a Brick whose bridge has no GPU path
/// (`pocket-fb` without `--gl`, or one that lost it) the CPU copy ignores them, and a row that does nothing is worse than none.
/// Settings > Screen frames follows the same answer. With `POCKET_BRICK_GL=1` and a working GPU they all come back.
pub fn picture_rows_out() -> bool {
    // The dArkOS and BaseOS hosts use the same bridge without `--gl` until GL is enabled.
    (crate::card_host::here_or_brick() || crate::darkos::host()) && !crate::brick_picture::shaders_available()
}

/// Picture choices that are heavy for the Brick's GPU (GE8300, 786 432 pixels a picture; docs/BRICK-SHADERS.md has the counts and the
/// host timings): the menu says so beside the choice. (setting key, value). Light ones (Sharp, Soft, Crisp, the plain frames) are not listed.
pub const HEAVY: [(&str, &str); 3] = [("effect", "scanlines"), ("effect", "crt"), ("frame", "ambient")];

/// `choice` of the setting `key` with " (heavy)" after it when a PowerVR GE8300 TrimUI GPU draws it and it is one of
/// `HEAVY`; otherwise as is. Mali-G57 (`Board::SmartProS`) handles these shaders without the PowerVR bottleneck.
pub fn labelled(key: &str, value: &str, label: &str) -> String {
    labelled_on(board(), key, value, label)
}

pub fn labelled_on(board: Option<Board>, key: &str, value: &str, label: &str) -> String {
    if board.is_some_and(Board::is_powervr) && HEAVY.contains(&(key, value)) {
        format!("{label} (heavy)")
    } else {
        label.to_string()
    }
}

/// PCE Fast reads this exact filename; the broader ROCKNIX check accepts other System Cards.
pub fn missing_bios(system: &str, directory: &Path) -> Option<String> {
    start_bios(system, directory).map(|(message, _)| message)
}

/// `missing_bios` with the files it asks for: Game check names the same ones, so it never says "fine" for a game the
/// Brick's start refuses (`game_check::Input::start_bios`; 02.12.2026: Game check took syscard2.pce for PC Engine CD).
pub fn start_bios(system: &str, directory: &Path) -> Option<(String, &'static [&'static str])> {
    if uses_card_cores() {
        card_missing_bios(system, directory)
    } else {
        None
    }
}

/// Card BIOS checks that give a clear message before launching a core that needs firmware files in `Roms/bios`.
pub(crate) fn card_missing_bios(system: &str, directory: &Path) -> Option<(String, &'static [&'static str])> {
    const OPERA_BIOS: &[&str] = &[
        "panafz1.bin",
        "panafz10.bin",
        "panafz10-norsa.bin",
        "panafz10e-anvil.bin",
        "goldstar.bin",
        "sanyotry.bin",
    ];
    const CD32_BIOS: &[&str] = &["kick40060.CD32", "kick40060.CD32.ext"];
    const MSX_BIOS: &[&str] = &["Databases/msxromdb.xml", "Machines/Shared Roms/MSX.rom"];
    const COLECO_BIOS: &[&str] = &["Databases/colecodb.xml", "Machines/COL - ColecoVision/coleco.rom"];
    match system {
        "pcenginecd" if !directory.join("syscard3.pce").is_file() => {
            Some(("PC Engine CD needs a BIOS file in Roms/bios: syscard3.pce".into(), &["syscard3.pce"]))
        }
        "atarist" if !directory.join("tos.img").is_file() => {
            Some(("Atari ST needs a TOS ROM in Roms/bios: tos.img".into(), &["tos.img"]))
        }
        "3do" if !OPERA_BIOS.iter().any(|f| directory.join(f).is_file()) => {
            Some(("3DO needs a BIOS file in Roms/bios (for example panafz1.bin or panafz10.bin)".into(), OPERA_BIOS))
        }
        "amigacd32" if !CD32_BIOS.iter().all(|f| directory.join(f).is_file()) => {
            Some(("Amiga CD32 needs Kickstart files in Roms/bios: kick40060.CD32 and kick40060.CD32.ext".into(), CD32_BIOS))
        }
        "msx" | "msx1" | "msx2" | "msx2+" if !MSX_BIOS.iter().all(|f| directory.join(f).is_file()) => {
            Some(("MSX needs blueMSX system data in Roms/bios: Databases/msxromdb.xml and Machines/Shared Roms/MSX.rom".into(), MSX_BIOS))
        }
        "colecovision" if !COLECO_BIOS.iter().all(|f| directory.join(f).is_file()) => {
            Some(("ColecoVision needs blueMSX system data in Roms/bios: Databases/colecodb.xml and Machines/COL - ColecoVision/coleco.rom".into(), COLECO_BIOS))
        }
        _ => None,
    }
}

/// Use the card's bundled engine data instead of ROCKNIX's /usr/share directory.
pub fn prepare_scummvm(bios: &Path) -> bool {
    if !uses_card_cores() { return false; }
    prepare_scummvm_in(bios, Path::new("/storage/roms/scummvm/.saves"))
}

fn prepare_scummvm_in(bios: &Path, saves: &Path) -> bool {
    let path = bios.join("scummvm.ini");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let _ = std::fs::create_dir_all(saves);
    if let Some(updated) = crate::hostsys::scummvm_ini(&text, Path::is_dir) {
        let updated = card_scummvm_ini(&updated, bios);
        let _ = std::fs::write(path, updated);
    }
    true
}

fn card_scummvm_ini(text: &str, bios: &Path) -> String {
    text.replace("extrapath=/usr/share/scummvm", &format!("extrapath={}/scummvm/extra", bios.display()))
        .replace("themepath=/usr/share/scummvm", &format!("themepath={}/scummvm/theme", bios.display()))
        .replace("savepath=/storage/.local/share/scummvm/saves", "savepath=/storage/roms/scummvm/.saves")
}

/// The core NextUI's card has for a system whose default core (`hostsys::HANDHELD_CORES`) it does not have: gpSP for mGBA, FCEUmm for
/// Nestopia (2026-11-02: GBA asked for mgba_libretro.so, which is not on the card). The other systems keep their cores (gambatte,
/// snes9x are there), and PicoDrive for every Sega system. One place to change when the card's cores change.
pub fn core_for(core: &'static str) -> &'static str {
    if crate::baseos::host() {
        return core_on_baseos(core, crate::store::core_path("genesis_plus_gx").is_file());
    }
    if crate::paperplane::host() {
        return core_in_bundle(core, |c| crate::store::core_path(c).is_file());
    }
    if !crate::device::brick() {
        return core;
    }
    core_on_brick(core, standalone())
}

/// `core_for` on BaseOS: keeps `genesis_plus_gx` when its core is installed on the card (instead of rewriting it to
/// `picodrive`), keeps `gearsystem`, and uses `gpsp` for `mgba`.
fn core_on_baseos(core: &'static str, has_genesis_plus_gx: bool) -> &'static str {
    match core {
        "genesis_plus_gx" => if has_genesis_plus_gx { "genesis_plus_gx" } else { "picodrive" },
        "mgba" => "gpsp",
        other => other,
    }
}

/// `core_for` on PaperPlaneOS, whose core bundle is a package of its own: `core` where the bundle has it, else the one
/// there that plays the same games. With neither it stays `core`, and the start says which one is missing.
fn core_in_bundle(core: &'static str, installed: impl Fn(&str) -> bool) -> &'static str {
    let spare = match core {
        "mgba" => "gpsp",
        "nestopia" => "fceumm",
        "genesis_plus_gx" | "gearsystem" => "picodrive",
        _ => return core,
    };
    if !installed(core) && installed(spare) { spare } else { core }
}

/// `core_for` on a Brick, `standalone` or with NextUI's card.
fn core_on_brick(core: &'static str, standalone: bool) -> &'static str {
    // PicoDrive plays what the Mega Drive core and Gearsystem play elsewhere (Mega Drive, Master System, Game Gear), on NextUI's card
    // and on the standalone card alike: it is the one Sega core either has.
    if matches!(core, "genesis_plus_gx" | "gearsystem") {
        return "picodrive";
    }
    // The standalone card has gpSP too (the one that ran 59.98 fps on the real Brick) and keeps Nestopia for NES; FCEUmm is on the card to choose.
    if standalone {
        return if core == "mgba" { "gpsp" } else { core };
    }
    match core {
        "mgba" => "gpsp",
        "nestopia" => "fceumm",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_source_rule_brick_profile() {
        let d=crate::testutil::TestDir::new("brick-profile-file-rule");
        for (rel,seed) in [
            ("etc/model",b"Trimui Brick Pro\n".as_slice()),
            ("proc/device-tree/model",b"Trimui Brick Pro\0".as_slice()),
            ("proc/device-tree/compatible",b"trimui,brick-pro\0".as_slice()),
            ("sys/firmware/devicetree/base/model",b"Trimui Brick Pro\0".as_slice()),
            ("sys/firmware/devicetree/base/compatible",b"trimui,brick-pro\0".as_slice()),
            ("usr/trimui/bin/MainUI",b"Trimui Smart Pro\0".as_slice()),
            ("sys/class/graphics/fb0/virtual_size",b"1280,2880\n".as_slice()),
            ("logs/boot.log",b"Reader rule boot log\n".as_slice()),
            ("input-devices",b"Reader rule input device\n".as_slice()),
        ] {
            let file=d.join(rel);std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            for (label,bytes) in crate::file_faults::faults(seed) {
                let _=std::fs::remove_file(&file);if let Some(bytes)=bytes {std::fs::write(&file,bytes).unwrap();}
                let board=board_at(&d);assert!(!board.name().is_empty());
                let report=report_section_for(Some(Board::SmartPro),&d.join("input-devices"),Some(&d));assert!(report.contains("[boot_log]"));
                if label=="valid" {
                    if rel=="logs/boot.log" {assert!(report.contains("Reader rule boot log"));}
                    else if rel=="input-devices" {assert!(report.contains("Reader rule input device"));}
                    else {assert_eq!(board,if rel.contains("MainUI") || rel.contains("virtual_size") {Board::SmartPro}else{Board::BrickPro});}
                }
            }
            let _=std::fs::remove_file(file);
        }
        let bios=d.join("bios");std::fs::create_dir_all(&bios).unwrap();let file=bios.join("scummvm.ini");
        for (label,bytes) in crate::file_faults::faults(b"[scummvm]\nextrapath=/usr/share/scummvm\n[reader]\npath=/reader/game\n") {
            let _=std::fs::remove_file(&file);if let Some(bytes)=bytes {std::fs::write(&file,bytes).unwrap();}
            assert!(prepare_scummvm_in(&bios,&d.join("scummvm-saves")));
            let text=std::fs::read_to_string(&file).unwrap();assert!(!text.trim().is_empty());if label=="valid" {assert!(text.contains("[reader]"));}
        }
    }
    use crate::device::{self, Model};
    use crate::testutil::TestDir;

    #[test]
    fn the_brick_is_found_by_its_stock_system_and_the_nextui_card() {
        let d = TestDir::new("brick-detect");
        assert!(!detected(&*d));
        std::fs::create_dir_all(&*d.join("usr/trimui/bin")).unwrap();
        std::fs::write(&*d.join("usr/trimui/bin/MainUI"), b"x").unwrap();
        assert!(!detected(&*d), "stock system alone is not NextUI");
        std::fs::create_dir_all(&*d.join("mnt/SDCARD/.system")).unwrap();
        assert!(detected(&*d));
        let dev = device::read(&*d);
        assert_eq!(dev.model, Some(Model::Brick(Board::Brick)));
        assert_eq!((dev.screen(), dev.has_fan(), dev.has_touch(), dev.has_sticks(), dev.has_wifi()), ((1024, 768), false, false, false, false));
        assert_eq!(dev.ram_mb(), Some(1024));
    }

    #[test]
    fn the_override_names_it_and_settings_leave_out_what_nextui_owns() {
        assert_eq!(device::from_override("brick").model, Some(Model::Brick(Board::Brick)));
        for k in ["radios", "updates", "tools", "perf_fan", "time", "tailscale"] {
            assert!(device::hides(k, false, true), "{k}");
        }
        assert!(!device::hides("looks", false, true) && !device::hides("sound", false, true));
    }

    #[test]
    fn the_brick_plays_sega_games_with_picodrive_and_gba_with_gpsp() {
        for standalone in [false, true] {
            for core in ["genesis_plus_gx", "gearsystem"] {
                assert_eq!(core_on_brick(core, standalone), "picodrive", "{core}");
            }
            assert_eq!((core_on_brick("mgba", standalone), core_on_brick("pcsx_rearmed", standalone), core_on_brick("snes9x", standalone)), ("gpsp", "pcsx_rearmed", "snes9x"));
        }
        assert_eq!((core_on_brick("nestopia", false), core_on_brick("nestopia", true)), ("fceumm", "nestopia"));
    }

    #[test]
    fn baseos_keeps_genesis_plus_gx_when_installed_and_falls_back_when_absent() {
        assert_eq!(core_on_baseos("genesis_plus_gx", true), "genesis_plus_gx");
        assert_eq!(core_on_baseos("genesis_plus_gx", false), "picodrive");
        assert_eq!(core_on_baseos("gearsystem", true), "gearsystem");
        assert_eq!(core_on_baseos("mgba", true), "gpsp");
        assert_eq!(core_on_baseos("nestopia", true), "nestopia");
        assert_eq!(additional_core_for("segacd", true, false, false), Some("genesis_plus_gx"));
        assert_eq!(additional_core_for("segacd", false, false, false), Some("picodrive"));
        assert_eq!(additional_core_for("saturn", false, true, false), Some("yabasanshiro"));
        assert_eq!(additional_core_for("saturn", false, false, false), Some("yabause"));
        assert_eq!(additional_core_for("n64", true, true, false), Some("mupen64plus_next"));
        assert_eq!(core_on_baseos("pcsx_rearmed", true), "pcsx_rearmed");
    }

    /// The arcade folders of the built-in lists (deploy/brick, deploy/baseos): all there, ZIP sets only, and on the Brick
    /// every system's default core is one the card is checked for at its start. The card has no MAME core, so `arcade`
    /// plays in FinalBurn Neo there and in MAME 2003-Plus on BaseOS.
    #[test]
    fn every_arcade_folder_is_listed_and_every_brick_default_core_is_on_the_card() {
        let repo = |f: &str| std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(f)).unwrap();
        let listed = |f: &str| crate::library::all_systems(&Path::new(env!("CARGO_MANIFEST_DIR")).join(f)).unwrap();
        let start = repo("deploy/brick/start.sh");
        let checked = start.lines().find(|l| l.starts_with("for c in ") && l.contains("_libretro.so")).expect("start.sh's core check");
        let on_card: Vec<&str> = checked["for c in ".len()..checked.find(';').unwrap()].split_whitespace().collect();
        let covers = start.lines().find_map(|l| l.strip_prefix("COVER_SYSTEMS=\"")).unwrap().trim_end_matches('"');
        let covers: Vec<&str> = covers.split_whitespace().collect();

        let brick = listed("deploy/brick/es_systems.cfg");
        for s in brick.iter().filter(|s| s.id != "ports") {
            let usual = crate::hostsys::HANDHELD_CORES.iter().find(|(id, _)| *id == s.id).map(|(_, core)| *core)
                .or_else(|| crate::hostsys::find(&s.id).map(|h| h.core));
            let core = additional_core_on_card(&s.id).or_else(|| usual.map(|core| core_on_brick(core, true)));
            let core = core.unwrap_or_else(|| panic!("{}: no core", s.id));
            assert!(on_card.contains(&core), "{}: starts with {core}, which the card does not have", s.id);
            assert!(covers.contains(&s.id.as_str()), "{}: its covers are not on the card", s.id);
        }
        for (list, file) in [(&brick, "deploy/brick/es_systems.cfg"), (&listed("deploy/baseos/es_systems.cfg"), "deploy/baseos/es_systems.cfg")] {
            for id in ["fbn", "fbneo", "arcade"] {
                let s = list.iter().find(|s| s.id == id).unwrap_or_else(|| panic!("{file}: no {id}"));
                assert!(!s.extensions.is_empty() && s.extensions.iter().all(|e| e == "zip"), "{file}: {id} takes {:?}", s.extensions);
            }
        }
        for id in ["fbn", "fbneo"] {
            assert_eq!(crate::hostsys::find(id).map(|h| h.core), Some("fbneo"), "{id}");
            assert_eq!(additional_core_for(id, true, true, true), Some("fbneo"), "{id} on BaseOS");
        }
        assert_eq!(additional_core_on_card("arcade"), Some("fbneo"));
        assert_eq!(additional_core_for("arcade", true, true, true), Some("mame2003_plus"));
    }

    #[test]
    fn additional_card_cores_are_the_card_systems_only() {
        for (system, core) in [("fds", "fceumm"), ("sg-1000", "gearsystem"), ("segacd", "picodrive"), ("sega32x", "picodrive"),
            ("pcenginecd", "beetle_pce_fast"), ("supergrafx", "beetle_supergrafx"), ("pokemini", "pokemini"), ("virtualboy", "beetle_vb"),
            ("pico-8", "fake08"), ("tic-80", "tic80"), ("nds", "dsperate"), ("pc", "dosbox_pure"),
            ("pc-9800", "np2kai"), ("pc98", "np2kai"), ("scummvm", "scummvm"), ("saturn", "yabause"),
            ("amiga", "puae"), ("amiga600", "puae"), ("amiga1200", "puae"), ("amigacd32", "puae"),
            ("c64", "vice_x64"), ("msx", "bluemsx"), ("msx2", "bluemsx"), ("colecovision", "bluemsx"),
            ("zxspectrum", "fuse"), ("amstradcpc", "cap32"), ("atarist", "hatari"),
            ("mame", "fbneo"), ("arcade", "fbneo"), ("fbneo", "fbneo"), ("3do", "opera"),
            ("ngp", "beetle_ngp"), ("ngpc", "beetle_ngp"), ("wonderswan", "beetle_wswan"),
            ("wonderswancolor", "beetle_wswan"), ("pcengine", "beetle_pce_fast"), ("atarilynx", "handy"),
            ("atari2600", "stella"), ("atari7800", "prosystem"), ("fbn", "fbneo"), ("neogeo", "fbneo"),
            ("cps1", "fbneo"), ("cps2", "fbneo"), ("cps3", "fbneo"),
            ("n64", "mupen64plus_next"), ("psp", "ppsspp"), ("dreamcast", "flycast")] {
            assert_eq!(additional_core_on_card(system), Some(core), "{system}");
        }
        for system in ["naomi", "atomiswave"] {
            assert_eq!(additional_core_on_card(system), None);
        }
    }

    #[test]
    fn dreamcast_keeps_flycast_by_default_and_respects_an_installed_choice() {
        use crate::emu_choice::{resolve, Cfg, Ctx};
        for installed in [true, false] {
            let ctx = Ctx {
                system: "dreamcast", emulators: &[], pocket_core: additional_core_on_card("dreamcast"),
                pocket_cores: dreamcast_cores_on_card(installed), file_ok: true, fell_back: false,
                default_override: None, rocknix_first: false,
            };
            let menu = crate::emu_choice::choices(&ctx);
            assert_eq!(menu[0].core, "flycast");
            assert_eq!(menu.iter().any(|r| r.core == "nodosumi"), installed);
            let play = |text| resolve(&ctx, &Cfg::parse(text), Some("Game.chd")).runner.core;
            assert_eq!(play(""), "flycast");
            assert_eq!(play("dreamcast.emulator=pocket-core\ndreamcast.core=flycast"), "flycast");
            assert_eq!(play("dreamcast.emulator=pocket-core\ndreamcast.core=nodosumi"),
                if installed { "nodosumi" } else { "flycast" });
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn paperplane_selects_installed_alternatives() {
        let extras = ["genesis_plus_gx", "yabasanshiro", "mame2003_plus"];
        crate::paperplane::check_hosts_with_cores(&extras, |host| {
            let card = matches!(host, "paperplane" | "baseos");
            for (system, core) in [("segacd", extras[0]), ("saturn", extras[1]), ("arcade", extras[2])] {
                // The Brick's own card has none of them and stays with its usual cores.
                let usual = (host == "brick-card").then(|| additional_core_on_card(system).unwrap());
                assert_eq!(additional_core(system), card.then_some(core).or(usual), "{system}");
            }
        });
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn paperplane_uses_card_cores_and_requires_system_card_three() {
        crate::paperplane::check_hosts(|host| {
            let card = matches!(host, "paperplane" | "baseos" | "brick-card");
            assert_eq!(uses_card_cores(), card);
            assert_eq!(additional_core("pcenginecd"), card.then_some("beetle_pce_fast"));
            assert_eq!(additional_core("segacd"), card.then_some("picodrive"));
            assert_eq!(additional_core("saturn"), card.then_some("yabause"));
            assert_eq!(additional_core("arcade"), match host {
                "paperplane" | "brick-card" => Some("fbneo"),
                "baseos" => Some("mame2003_plus"),
                _ => None,
            });
            let dir = TestDir::new("card-bios");
            std::fs::write(dir.join("syscard2.pce"), b"old").unwrap();
            assert_eq!(start_bios("pcenginecd", &dir).map(|(_, files)| files), card.then_some(&["syscard3.pce"][..]));
            std::fs::write(dir.join("syscard3.pce"), b"new").unwrap();
            assert!(start_bios("pcenginecd", &dir).is_none());
        });
    }

    /// Which of its folders `core_follows_bundle` gave the host it starts.
    #[cfg(target_os = "linux")]
    const BUNDLE: &str = "PAPERPLANE_TEST_BUNDLE";

    /// PaperPlaneOS: a game's usual core stays wherever the bundle has it, and the one that plays the same games steps in only
    /// where it is missing. With neither, the start names the usual one.
    #[cfg(target_os = "linux")]
    #[test]
    fn core_follows_bundle() {
        let pairs = [("mgba", "gpsp"), ("nestopia", "fceumm"), ("genesis_plus_gx", "picodrive"), ("gearsystem", "picodrive")];
        // Each bundle is a folder of this test's own, filled before the hosts start and only read by them.
        let dir = TestDir::new("core-bundle");
        for (bundle, usual, spare) in [("both", true, true), ("usual", true, false), ("spare", false, true), ("none", false, false)] {
            let folder = dir.join(bundle);
            std::fs::create_dir(&folder).unwrap();
            for (core, other) in pairs {
                for c in [usual.then_some(core), spare.then_some(other)].into_iter().flatten() {
                    std::fs::write(folder.join(format!("{c}_libretro.so")), b"core").unwrap();
                }
            }
            crate::paperplane::check_hosts_with(|cmd, _| { cmd.env("POCKETUI_CORES", &folder).env(BUNDLE, bundle); }, |host| {
                let bundle = std::env::var(BUNDLE).unwrap();
                for (core, spare) in pairs {
                    match host {
                        "paperplane" => assert_eq!(core_for(core), if bundle == "spare" { spare } else { core }, "{core} with {bundle}"),
                        "linux" | "darkos" => assert_eq!(core_for(core), core, "{core} with {bundle}"),
                        _ => {}
                    }
                }
                // These two never look at PaperPlaneOS's rule.
                match host {
                    "baseos" => assert_eq!((core_for("mgba"), core_for("gearsystem")), ("gpsp", "gearsystem")),
                    "brick-card" => assert_eq!((core_for("mgba"), core_for("gearsystem")), ("gpsp", "picodrive")),
                    _ => assert_eq!(core_for("snes9x"), "snes9x"),
                }
            });
        }
    }

    /// The host tests write only into folders of their own: a core folder and a test case already in the environment (a card
    /// mounted for a run by hand) stay byte for byte as they are, and the tests still check every host.
    #[cfg(target_os = "linux")]
    #[test]
    fn host_tests_leave_a_core_folder_from_outside_alone() {
        let card = TestDir::new("someone-elses-cores");
        let cores = ["mgba", "gpsp", "nestopia", "fceumm", "genesis_plus_gx", "gearsystem", "picodrive", "flycast"];
        for core in cores {
            std::fs::write(card.join(format!("{core}_libretro.so")), format!("the player's own {core}")).unwrap();
        }
        let listing = || {
            let mut v: Vec<_> = std::fs::read_dir(&*card).unwrap().map(|e| e.unwrap().path()).map(|p| (p.clone(), std::fs::read(p).unwrap())).collect();
            v.sort();
            v
        };
        let before = listing();
        for test in ["core_follows_bundle", "paperplane_selects_installed_alternatives"] {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &format!("brick_profile::tests::{test}"), "--nocapture"])
                .env("PAPERPLANE_TEST_CASE", "paperplane").env("POCKETUI_HOST", "paperplane")
                .env("POCKETUI_CORES", &*card).output().unwrap();
            let log = String::from_utf8_lossy(&out.stdout);
            assert!(listing() == before, "{test} changed a folder that isn't its own");
            assert!(out.status.success() && log.contains("1 passed"), "{test}: {log}{}", String::from_utf8_lossy(&out.stderr));
        }
    }

    #[test]
    fn pce_fast_requires_the_filename_it_actually_opens() {
        let dir = TestDir::new("brick-pce-bios");
        std::fs::write(dir.join("syscard2.pce"), b"test").unwrap();
        assert!(card_missing_bios("pcenginecd", &dir).unwrap().0.contains("syscard3.pce"));
        std::fs::write(dir.join("syscard3.pce"), b"test").unwrap();
        assert!(card_missing_bios("pcenginecd", &dir).is_none());
        assert!(card_missing_bios("pcengine", &dir).is_none());
    }

    #[test]
    fn extra_card_systems_check_required_bios_files() {
        let dir = TestDir::new("brick-extra-bios");
        assert!(card_missing_bios("atarist", &dir).unwrap().0.contains("tos.img"));
        std::fs::write(dir.join("tos.img"), b"tos").unwrap();
        assert!(card_missing_bios("atarist", &dir).is_none());

        assert!(card_missing_bios("3do", &dir).unwrap().0.contains("panafz1.bin"));
        std::fs::write(dir.join("panafz10.bin"), b"3do").unwrap();
        assert!(card_missing_bios("3do", &dir).is_none());

        assert!(card_missing_bios("amigacd32", &dir).unwrap().0.contains("kick40060.CD32"));
        std::fs::write(dir.join("kick40060.CD32"), b"k1").unwrap();
        assert!(card_missing_bios("amigacd32", &dir).is_some(), "needs both CD32 kickstart files");
        std::fs::write(dir.join("kick40060.CD32.ext"), b"k2").unwrap();
        assert!(card_missing_bios("amigacd32", &dir).is_none());
        assert!(card_missing_bios("amiga", &dir).is_none(), "regular Amiga can use built-in AROS");

        assert!(card_missing_bios("msx", &dir).unwrap().0.contains("msxromdb.xml"));
        std::fs::create_dir_all(dir.join("Databases")).unwrap();
        std::fs::create_dir_all(dir.join("Machines/Shared Roms")).unwrap();
        std::fs::write(dir.join("Databases/msxromdb.xml"), b"<db/>").unwrap();
        std::fs::write(dir.join("Machines/Shared Roms/MSX.rom"), b"rom").unwrap();
        assert!(card_missing_bios("msx", &dir).is_none());

        assert!(card_missing_bios("colecovision", &dir).unwrap().0.contains("coleco.rom"));
        std::fs::create_dir_all(dir.join("Machines/COL - ColecoVision")).unwrap();
        std::fs::write(dir.join("Databases/colecodb.xml"), b"<db/>").unwrap();
        std::fs::write(dir.join("Machines/COL - ColecoVision/coleco.rom"), b"col").unwrap();
        assert!(card_missing_bios("colecovision", &dir).is_none());
    }

    #[test]
    fn scummvm_uses_card_data_and_preserves_game_sections() {
        let text = "[scummvm]\nextrapath=/usr/share/scummvm\nthemepath=/usr/share/scummvm\nsavepath=/storage/.local/share/scummvm/saves\n[game]\npath=/storage/roms/scummvm/game\n";
        let updated = card_scummvm_ini(text, Path::new("/storage/roms/bios"));
        assert!(updated.contains("extrapath=/storage/roms/bios/scummvm/extra"));
        assert!(updated.contains("themepath=/storage/roms/bios/scummvm/theme"));
        assert!(updated.contains("savepath=/storage/roms/scummvm/.saves"));
        assert!(updated.ends_with("[game]\npath=/storage/roms/scummvm/game\n"));
    }

    /// The same card on a Smart Pro (docs/TRIMUI-SMART-PRO.md): found by fb0's width, then by MainUI's name; anything else stays the
    /// Brick it was before the Smart Pro existed, so no firmware string can turn a Brick into something it is not.
    #[test]
    fn the_smart_pro_is_told_from_the_brick_by_its_screen_then_mainui() {
        let never = || -> Vec<u8> { panic!("fb0 decided, MainUI is not read") };
        assert_eq!(board_from("1280,2880\n", never), Board::SmartPro);
        assert_eq!(board_from("1024,16384", never), Board::Brick);
        assert_eq!(board_from("", || b"\0Trimui Smart Pro\0".to_vec()), Board::SmartPro);
        assert_eq!(board_from("", || b"\0Trimui Brick\0".to_vec()), Board::Brick);
        assert_eq!(board_from("800,600", Vec::new), Board::Brick);
        let d = TestDir::new("smartpro-detect");
        std::fs::create_dir_all(&*d.join("usr/trimui/bin")).unwrap();
        std::fs::write(&*d.join("usr/trimui/bin/MainUI"), b"x").unwrap();
        std::fs::create_dir_all(&*d.join("mnt/SDCARD/.system")).unwrap();
        std::fs::create_dir_all(&*d.join("sys/class/graphics/fb0")).unwrap();
        std::fs::write(&*d.join("sys/class/graphics/fb0/virtual_size"), "1280,2880").unwrap();
        let dev = device::read(&*d);
        assert_eq!((dev.model, dev.reported.as_str()), (Some(Model::Brick(Board::SmartPro)), "TrimUI Smart Pro (NextUI)"));
    }

    /// What a Smart Pro owner meets: its own name and screen, sticks (Settings and the Tour have the stick pages, menus move with the
    /// left stick), no F keys or slider (317 and 318 are no F1 and F2 there), no lights page until the rings are mapped, the design's
    /// type sizes (its panel is coarser than the Brick's), and it is called experimental. The Brick keeps every answer it had.
    #[test]
    fn the_smart_pro_profile_differs_from_the_brick_only_where_the_hardware_does() {
        let sp = device::from_override("smartpro");
        assert_eq!(sp.model, Some(Model::Brick(Board::SmartPro)));
        assert_eq!((sp.screen(), sp.has_sticks(), sp.has_fan(), sp.has_touch(), sp.ram_mb()), ((1280, 720), true, false, false, Some(1024)));
        let m = Model::Brick(Board::SmartPro);
        assert_eq!((m.name(), m.experimental(), m.played_on()), ("TrimUI Smart Pro", true, false));
        let sp = Board::SmartPro;
        assert!(!sp.fkeys() && !sp.slider() && !sp.leds() && !sp.larger_small_type() && sp.sticks());
        let brick = device::from_override("brick");
        assert_eq!(brick.model, Some(Model::Brick(Board::Brick)));
        assert_eq!((brick.screen(), brick.has_sticks()), ((1024, 768), false));
        let b = Board::Brick;
        assert!(b.fkeys() && b.slider() && b.leds() && b.larger_small_type() && !b.sticks() && b.played_on());
        assert_eq!((Model::Brick(b).name(), Model::Brick(b).experimental()), ("TrimUI Brick", false));
        assert_eq!((Board::by_key("SmartPro"), Board::by_key("brick"), Board::by_key("smart pro")), (Some(Board::SmartPro), Some(Board::Brick), None));
    }

    /// A Smart Pro owner's report (Report a problem) carries what we could not read ourselves: its input devices and the card's
    /// boot.log (the board start.sh found, the GPU's answer), the last 60 lines. A Brick's report has none of it, as before.
    #[test]
    fn a_smart_pro_report_carries_its_input_devices_and_boot_log_and_a_bricks_does_not() {
        let d = TestDir::new("smartpro-report");
        std::fs::write(d.join("devices"), "N: Name=\"TRIMUI Player1\"\n").unwrap();
        std::fs::create_dir_all(d.join("card/logs")).unwrap();
        let boot: String = (0..100).map(|i| format!("line {i}\n")).collect();
        std::fs::write(d.join("card/logs/boot.log"), boot + "board: smartpro (fb0 1280,1440)\n").unwrap();
        let s = report_section_for(Some(Board::SmartPro), &d.join("devices"), Some(&d.join("card")));
        assert!(s.contains("[input_devices]\nN: Name=\"TRIMUI Player1\"") && s.contains("[boot_log]\n") && s.contains("board: smartpro"), "{s}");
        assert!(!s.contains("line 40\n") && s.contains("line 41\n"), "only the end of boot.log: {s}");
        assert_eq!(report_section_for(Some(Board::Brick), &d.join("devices"), Some(&d.join("card"))), "");
        assert_eq!(report_section_for(None, &d.join("devices"), None), "");
        assert!(report_section_for(Some(Board::SmartPro), &d.join("none"), None).contains("[input_devices]\n(missing)"));
    }

    #[test]
    fn brickpro_detection_never_confuses_the_shared_1024_screen_with_a_plain_brick() {
        // Synthetic rootfs fixtures: identity strings from NextUI, not captures from our hardware.
        for (fb, main, model, compatible, i2c, want) in [
            ("1024,16384", "Trimui Brick Pro", "", "", false, "brickpro"),
            ("1024,16384", "Trimui Brick", "", "", true, "brickpro"),
            ("", "", "Trimui Brick Pro", "", false, "brickpro"),
            ("1024,768", "", "TG4040", "", false, "brickpro"),
            ("1024,768", "", "", "trimui,brick-pro\0allwinner,sun50iw10p1\0", false, "brickpro"),
            ("1024,16384", "Trimui Brick", "TG3040", "allwinner,sun50iw10p1", false, "brick"),
            ("1280,2880", "Trimui Smart Pro", "TG5040", "", false, "smartpro"),
            ("", "Trimui Smart Pro", "", "", false, "smartpro"),
            ("", "", "", "allwinner,sun50iw10p1", false, "brick"),
            ("1024,16384", "", "TG3040", "", false, "brick"),
        ] {
            let d = TestDir::new("brickpro-detection");
            for (file, value) in [("sys/class/graphics/fb0/virtual_size", fb), ("usr/trimui/bin/MainUI", main),
                ("etc/model", model), ("proc/device-tree/compatible", compatible)] {
                let path = d.join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, value).unwrap();
            }
            if i2c { std::fs::create_dir_all(d.join("dev")).unwrap(); std::fs::write(d.join("dev/i2c-3"), "").unwrap(); }
            assert_eq!(board_at(&d).key(), want, "fb={fb}, MainUI={main}, model={model}, dt={compatible}, i2c={i2c}");
            assert_eq!(legacy_input_fkeys_at(Some(Board::Brick), &d), want == "brick" && main == "Trimui Brick",
                "even a stale Brick override must fail safe without a verified plain-Brick identity");
        }
    }

    #[test]
    fn brickpro_reuses_the_brick_screen_and_smart_pro_sticks_but_only_proven_controls() {
        let dev = device::from_override("brickpro");
        assert_eq!(dev.model, Some(Model::Brick(Board::BrickPro)));
        assert_eq!((dev.screen(), dev.has_sticks(), dev.has_touch(), dev.has_fan()), ((1024,768),true,false,false));
        let b = Board::BrickPro;
        assert!(b.fkeys() && b.sticks() && b.experimental());
        // Its lights are ours to put out and colour, all together (no Each light), and gpio243 drives its FN switch.
        assert!(b.slider() && b.leds() && !b.each_light() && !b.larger_small_type());
        assert!(Board::Brick.each_light() && !Board::SmartPro.leds() && !Board::SmartPro.slider());
        assert_eq!(dev.about_line().as_deref(), Some("TrimUI Brick Pro (experimental)"));
        let d = TestDir::new("brickpro-report");
        std::fs::write(d.join("devices"), "N: Name=TRIMUI Player1").unwrap();
        let report = report_section_for(Some(b), &d.join("devices"), None);
        assert!(report.contains("[input_devices]\nN: Name=TRIMUI Player1") && report.contains("[boot_log]"));
    }

    #[test]
    fn only_its_own_pad_crosses_x_and_y() {
        assert!(is_pad("TRIMUI Player1") && is_pad(" TRIMUI Player1 "));
        assert!(!is_pad("Xbox Wireless Controller") && !is_pad("sunxi-keyboard"));
    }

    #[test]
    fn legacy_input_fkeys_caches_mainui_identity_after_first_probe() {
        let d = TestDir::new("legacy-fkeys-cache");
        let main_ui = d.join("usr/trimui/bin/MainUI");
        std::fs::create_dir_all(main_ui.parent().unwrap()).unwrap();
        std::fs::write(&main_ui, "Trimui Brick").unwrap();

        let slot = std::sync::OnceLock::new();
        assert!(legacy_input_fkeys_cached(&slot, Some(Board::Brick), &d));

        // Remove MainUI from the synthetic root: repeated evdev opens must reuse the cached decision
        // instead of re-reading MainUI from flash on every device open.
        std::fs::remove_file(&main_ui).unwrap();
        assert!(!legacy_input_fkeys_at(Some(Board::Brick), &d), "uncached probe reflects removal");
        for _ in 0..20 {
            assert!(
                legacy_input_fkeys_cached(&slot, Some(Board::Brick), &d),
                "cached probe must not re-read MainUI after first check"
            );
        }
    }

    #[test]
    fn smartpros_detection_precedes_brickpro_and_smartpro() {
        for (fb, main, model, compatible, i2c, want) in [
            ("1280,2880", "Trimui Smart Pro S", "", "", false, "smartpros"),
            ("1280,2880", "", "TG5050", "", true, "smartpros"),
            ("1024,16384", "Trimui Brick Pro", "", "allwinner,a523\0arm,sun55iw3p1\0", true, "smartpros"),
            ("", "", "sun55iw3", "", false, "smartpros"),
            ("1280,2880", "Trimui Smart Pro", "TG5040", "allwinner,sun50iw10p1", false, "smartpro"),
            ("1024,16384", "Trimui Brick Pro", "TG4040", "allwinner,sun50iw10p1", true, "brickpro"),
            ("1024,16384", "Trimui Brick", "TG3040", "allwinner,sun50iw10p1", false, "brick"),
        ] {
            let d = TestDir::new("smartpros-detect");
            for (file, value) in [
                ("sys/class/graphics/fb0/virtual_size", fb),
                ("usr/trimui/bin/MainUI", main),
                ("etc/model", model),
                ("proc/device-tree/compatible", compatible),
            ] {
                let path = d.join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, value).unwrap();
            }
            if i2c {
                std::fs::create_dir_all(d.join("dev")).unwrap();
                std::fs::write(d.join("dev/i2c-3"), "").unwrap();
            }
            assert_eq!(board_at(&d).key(), want, "fb={fb}, MainUI={main}, model={model}, dt={compatible}, i2c={i2c}");
            if want == "smartpros" {
                assert!(!legacy_input_fkeys_at(Some(Board::SmartProS), &d));
                assert!(!legacy_input_fkeys_at(Some(Board::Brick), &d), "stale Brick override must never enable legacy fkeys on Smart Pro S");
            }
        }
    }

    #[test]
    fn smartpros_profile_has_fan_mali_slider_leds_and_no_legacy_fkeys() {
        let dev = device::from_override("smartpros");
        assert_eq!(dev.model, Some(Model::Brick(Board::SmartProS)));
        assert_eq!((dev.screen(), dev.has_sticks(), dev.has_touch(), dev.has_fan()), ((1280, 720), true, false, true));
        for other in [Board::Brick, Board::SmartPro, Board::BrickPro] {
            let d = device::from_override(other.key());
            assert!(!d.has_fan(), "{other:?} must remain fanless");
            assert!(other.is_powervr(), "{other:?} stays PowerVR");
        }
        let b = Board::SmartProS;
        assert!(b.has_fan() && !b.is_powervr() && b.sticks() && b.slider() && b.leds());
        assert!(!b.fkeys() && !b.each_light() && !b.larger_small_type() && b.experimental());
        assert_eq!(b.slider_gpio(), Some(363));
        assert_eq!(Board::Brick.slider_gpio(), Some(243));
        assert_eq!(Board::BrickPro.slider_gpio(), Some(243));
        assert_eq!(Board::SmartPro.slider_gpio(), None);
        assert_eq!(Board::by_key("smartpros"), Some(Board::SmartProS));
        for &(key, value) in &HEAVY {
            assert_eq!(labelled_on(Some(Board::SmartProS), key, value, "Choice"), "Choice", "Mali-G57 must not warn heavy on {key}={value}");
            for pvr in [Board::Brick, Board::SmartPro, Board::BrickPro] {
                assert_eq!(labelled_on(Some(pvr), key, value, "Choice"), "Choice (heavy)", "{pvr:?} keeps PowerVR heavy label on {key}={value}");
            }
        }
    }
}
