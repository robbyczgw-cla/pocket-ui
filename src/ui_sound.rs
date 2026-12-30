//! Subtle UI sounds of pocket-ui: a tick as the selection moves, confirm, back, a menu opening, the game
//! switcher, a refusal, and a tick on Vol+/Vol-.
//!
//! - Which sound: `main.rs` takes a [`View`] of the screen before and after each input and asks
//!   [`sound_for`]; code that refuses something (Load on an empty slot) says so with [`refuse`].
//! - Whether at all: [`allowed`]. Never while a game is being played (in a game only the pause menu, and
//!   the switcher over it, make sounds), not asleep, not when switched off. Not muted either ([`audible`]),
//!   which the mixer thread asks the system itself, right before it opens the output.
//! - The sounds are sample files (`assets/ui-sounds/`, [`synth`] decodes them): warm, tactile hardware sounds
//!   made with ElevenLabs sound effects; the cases' sounds ([`Sound::CaseOpen`], [`Sound::BoxOpen`]) and a disc's
//!   ([`Sound::DiscIn`], [`Sound::DiscDrop`]) are ElevenLabs sound effects too (`media-sounds.tsv`: prompt and cut of
//!   each). The hardware itself is heard in real recordings (licences in `assets/ui-sounds/SOURCES.md`): a cartridge, card or
//!   lid going in and coming out, the CRT switching on and off, a power switch ([`is_ritual_sound`]). Both kinds are cut
//!   and levelled by `scripts/ui-sounds/prep_media_sounds.py`. The mixer thread decodes all of them once when it starts.
//! - Retro style (`retro::on()`, one atomic load when a sound starts): Nav, Confirm, Back, Menu and Error play synthesised
//!   chiptune blips instead of the files ([`blip`]: pulse wave, a pitch step or sweep, fast envelope, light low-pass; nothing
//!   sampled). The mixer thread makes them once beside the files, levelled to 1.5-3 dB under the file each replaces
//!   ([`loudest_rms_db`]), so the volume setting and [`Config::gain`] work as before and nothing clips.
//! - The cases ([`opening`], [`going_in`]): X opens a game's case with its own sound, and the Cozy launch plays the
//!   case opening and the game going into the console as it goes in ([`hit_at`]), and pocket-core a CRT switching on
//!   with the picture's ([`Sound::CrtOn`]); Quick only a quiet click. They are queued at once with how long to wait ([`play_after`]), so
//!   nothing waits on the UI thread.
//! - Playing never blocks the UI thread: [`play`] only posts to the mixer thread, which owns the output.
//!   That is a native PipeWire stream through ALSA's `pipewire` device (`audio::Sink`, the same path as
//!   pocket-core), opened for the first sound and closed again after `KEEP_OPEN` of quiet, so an idle
//!   shelf keeps no stream running.
//! - Latency (measured in the virtual device, docs/HOST.md "UI sounds"): ROCKNIX runs PipeWire at a quantum of 1024
//!   frames (21 ms), and the output buffer then holds about one quantum of silence ahead of a new sound, which
//!   is picked up only when a blocked write returns. So on the shelf the output is opened at a quantum of
//!   `SHELF_QUANTUM` while sounds play (as pocket-core does for a game; not on Bluetooth), the mute check runs beside the opening
//!   instead of before it, and chunks are 128 frames. In a game the quantum is pocket-core's already.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::{cabinet::FormFactor, media::Game, pad::Button};

/// A and B as the Retroid prints them (see main.rs).
const CONFIRM: Button = Button::East;
const CANCEL: Button = Button::South;

/// The sounds, one per kind of feedback.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sound {
    /// The selection moved.
    Nav,
    /// Something was chosen or switched.
    Confirm,
    /// One level up, or a menu closed.
    Back,
    /// The pause menu or the quick settings opened.
    Menu,
    /// The game switcher opened.
    Switcher,
    /// What was asked can't be done (an empty save slot, settings that couldn't be saved).
    Error,
    /// Vol+ or Vol- changed the volume.
    Volume,
    /// A screenshot was saved (HOME + A in a game, `screenshot`): two quick, quiet clicks.
    Shutter,
    /// The Quick launch (`app_cabinet`): the cartridge or disc seated, a short click, played quietly ([`QUICK_DB`]).
    Insert,
    /// X on a game in a plastic case (keep case, jewel case, clamshell): the latch snaps, the lid knocks.
    CaseOpen,
    /// X on a game in a cardboard box (the cartridge systems): the tuck flap pulled open.
    BoxOpen,
    /// The Cozy launch: a cartridge slides into the slot and seats with a solid click.
    CartIn,
    /// `DiscIn`'s first part: a disc coming down on a rig's spindle or tray (`insert_rig`).
    DiscDrop,
    /// `DiscIn`'s rest: the rig's lid or tray shutting, the drive spinning up.
    DiscShut,
    /// The Cozy launch: a disc (or UMD) drops onto the spindle and the motor spins it up.
    DiscIn,
    /// The Cozy launch: a game card or memory card clicks into its port.
    CardIn,
    /// The Cozy launch's end: a CRT switched on, a thunk and a faint whine. pocket-core plays it into the game's sound
    /// as the picture's old-TV power-on starts (`crt_on`, its hook `crt-on`).
    CrtOn,
    /// A sealed game's first start (`shrink_wrap`): the shop's plastic film ripped off its case. A CC0 recording
    /// (Freesound 431217 by buzzatsea, `assets/ui-sounds/SOURCES.md`), not generated.
    WrapTear,
    // The ritual's mechanics (19.11.): real recordings of the hardware (`assets/ui-sounds/SOURCES.md`), cut and
    // levelled like the rest. One place for the sounds of the start and the way back, whoever plays them.
    /// The Cozy launch on a handheld: a Game Boy-style cartridge slides into the back and seats.
    HandheldCartIn,
    /// The way back: a cartridge pulled up out of a console's slot.
    CartOut,
    /// The way back: a handheld's cartridge pulled out of its back.
    HandheldCartOut,
    /// The way back: a game card pushed and popped out of its slot.
    CardOut,
    /// The way back: a top-loader's lid springs open (its eject button).
    LidOpen,
    /// The PSP's UMD door swinging open.
    UmdOpen,
    /// The PSP's UMD door clicking shut.
    UmdShut,
    /// The distinct movements of the front-loading NES.
    NesSlide,
    NesPress,
    NesDoorShut,
    /// The motor in a disc tray, on the way out and in.
    TrayOpen,
    TrayShut,
    /// The hinge and catch on the two shapes of disc case.
    JewelOpen,
    JewelShut,
    DvdOpen,
    DvdShut,
    /// An old TV's static on an empty channel, quiet, before the picture comes (`crt_on`).
    TvStatic,
    /// An old TV switching off (`eject::tv_off`).
    TvOff,
    /// A 3.5-inch floppy disk slid into an old computer's drive, seating with a clack (a DOS PC's, an Amiga's).
    FloppyIn,
    /// A 5.25-inch floppy disk slid into its drive and the drive's latch closed (a Commodore 64's 1541, an Apple II's).
    Floppy525In,
    /// A cassette tape put into a computer's deck, its door clicking shut (the ZX Spectrum +2's).
    TapeIn,
    /// A console's or handheld's power switch slid on.
    SwitchOn,
    /// The same switch slid off.
    SwitchOff,
}

/// The sounds of the cases and what goes into the console, which Settings → Screen & sound → Case sounds
/// switches apart from the menu sounds (`cozy_extras`).
pub fn is_case_sound(sound: Sound) -> bool {
    matches!(sound, Sound::Insert | Sound::CaseOpen | Sound::BoxOpen | Sound::CartIn | Sound::DiscIn | Sound::DiscDrop | Sound::DiscShut | Sound::CardIn | Sound::CrtOn | Sound::WrapTear)
        || is_ritual_sound(sound)
}

/// The ritual's mechanics: the way back's and the power switches' sounds and the old TV's static and switching off.
/// Case sounds like the rest (Settings → Screen & sound → Case sounds turns them off together).
pub fn is_ritual_sound(sound: Sound) -> bool {
    matches!(
        sound,
        Sound::HandheldCartIn | Sound::CartOut | Sound::HandheldCartOut | Sound::CardOut | Sound::LidOpen | Sound::UmdOpen | Sound::UmdShut
            | Sound::NesSlide | Sound::NesPress | Sound::NesDoorShut | Sound::TrayOpen | Sound::TrayShut
            | Sound::JewelOpen | Sound::JewelShut | Sound::DvdOpen | Sound::DvdShut
            | Sound::TvStatic | Sound::TvOff | Sound::SwitchOn | Sound::SwitchOff | Sound::FloppyIn | Sound::Floppy525In | Sound::TapeIn
    )
}

/// How much quieter than the other UI sounds the Quick launch's click plays, in dB.
pub const QUICK_DB: f32 = -6.0;

/// The sound of opening the game's box, by the box's material and catch.
pub fn opening(m: crate::media::Medium) -> Sound {
    use crate::game_box::Hull;
    match Hull::of(m) {
        Hull::CartBox => Sound::BoxOpen,
        Hull::Jewel => Sound::JewelOpen,
        Hull::Dvd => Sound::DvdOpen,
        _ => Sound::CaseOpen,
    }
}

/// The sound of closing the box. The other cases still use the same rustle or click either way.
pub fn closing(m: crate::media::Medium) -> Sound {
    use crate::game_box::Hull;
    match Hull::of(m) {
        Hull::Jewel => Sound::JewelShut,
        Hull::Dvd => Sound::DvdShut,
        _ => opening(m),
    }
}

/// The sound of the game's own medium going into the console. Generic cartridges use the system's form factor.
pub fn going_in(game: Game, form: FormFactor) -> Sound {
    use Game as G;
    match game {
        G::Cart if form == FormFactor::HandheldCart => Sound::HandheldCartIn,
        G::Snes | G::SnesUs | G::N64 | G::Nes | G::Cart | G::MegaDrive | G::MasterSystem | G::HuCard | G::NeoGeo => Sound::CartIn,
        G::Gb | G::Gbc | G::Gba | G::GameGear | G::NeoGeoPocket | G::WonderSwan | G::Lynx => Sound::HandheldCartIn,
        G::Disc | G::MiniDisc | G::Umd => Sound::DiscIn,
        G::Card | G::Card3ds | G::Memory => Sound::CardIn,
        // The Disk System's drive takes its Quick Disk with a floppy drive's clack.
        G::Floppy35 | G::QuickDisk => Sound::FloppyIn,
        G::Floppy525 => Sound::Floppy525In,
        G::Tape => Sound::TapeIn,
    }
}

/// The sound of the medium leaving its seat. Discs lift quietly after the drive opens.
pub fn coming_out(game: Game, form: FormFactor) -> Option<Sound> {
    match going_in(game, form) {
        Sound::CartIn => Some(Sound::CartOut),
        Sound::HandheldCartIn => Some(Sound::HandheldCartOut),
        Sound::CardIn => Some(Sound::CardOut),
        _ => None,
    }
}

/// How far into `sound` what it stands for happens: the cartridge seats, the disc drops, the card or the Quick click
/// clicks (the file's loudest moment). The launch queues it that much before the animation's moment.
pub fn hit_at(sound: Sound) -> Duration {
    Duration::from_millis(match sound {
        Sound::CartIn => 401,
        Sound::HandheldCartIn => 553,
        Sound::DiscIn | Sound::DiscDrop => 34,
        Sound::DiscShut => 390,
        Sound::CardIn => 59,
        Sound::Insert => 30,
        Sound::WrapTear => 203,
        Sound::CartOut => 171,
        Sound::HandheldCartOut => 204,
        Sound::CardOut => 349,
        Sound::LidOpen => 301,
        Sound::UmdOpen => 141,
        Sound::UmdShut => 150,
        Sound::NesSlide => 189,
        Sound::NesPress => 41,
        Sound::NesDoorShut => 37,
        Sound::JewelOpen => 100,
        Sound::JewelShut => 154,
        Sound::DvdOpen => 166,
        Sound::DvdShut => 111,
        Sound::TrayOpen => 128,
        Sound::TrayShut => 173,
        Sound::TvOff => 163,
        Sound::SwitchOn => 35,
        Sound::SwitchOff => 27,
        // The disk seats with a clack after its slide; the 5.25-inch drive's latch closes after the disk is in; the
        // tape seats in the deck.
        Sound::FloppyIn => 360,
        Sound::Floppy525In => 561,
        Sound::TapeIn => 103,
        _ => 0,
    })
}

/// What covers the shelf or the game, as far as the sounds care.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Overlay {
    #[default]
    None,
    PauseMenu,
    Switcher,
    QuickSettings,
    /// The power menu (long press of the power button), over everything else.
    PowerMenu,
}

/// The screen before and after an input: what covers it, and a fingerprint of everything that can move
/// (selection, page, values).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct View {
    pub overlay: Overlay,
    pub at: u64,
}

/// What happened. Taps and swipes on the touch screen arrive as the buttons they stand for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Input {
    Press(Button),
    Release(Button),
    /// A held direction stepped again.
    Repeat(Button),
    /// Vol+ or Vol- changed the volume (not brightness or colour with START or SELECT held).
    VolumeStep,
}

/// The sound for `input`, which turned `before` into `after`; `refused`: the input asked for something
/// that can't be done. None when nothing happened.
pub fn sound_for(input: Input, before: View, after: View, refused: bool) -> Option<Sound> {
    if refused {
        return Some(Sound::Error);
    }
    if input == Input::VolumeStep {
        return Some(Sound::Volume);
    }
    let chose = input == Input::Press(CONFIRM);
    if after.overlay != before.overlay {
        return Some(match (before.overlay, after.overlay) {
            (_, Overlay::Switcher) => Sound::Switcher,
            (_, Overlay::PowerMenu) => Sound::Menu,
            (Overlay::None, _) => Sound::Menu,
            _ if chose => Sound::Confirm,
            _ => Sound::Back,
        });
    }
    if after.at == before.at {
        return None;
    }
    match input {
        Input::Press(b) | Input::Repeat(b) if b == CONFIRM => Some(Sound::Confirm),
        Input::Press(b) if b == CANCEL => Some(Sound::Back),
        Input::Press(Button::Up | Button::Down | Button::Left | Button::Right | Button::L1 | Button::R1 | Button::L2 | Button::R2) => Some(Sound::Nav),
        Input::Repeat(_) => Some(Sound::Nav),
        Input::Press(_) => Some(Sound::Confirm),
        // SELECT let go on the shelf opened the search (`select_key`): as A on the Search row does.
        Input::Release(Button::Select) => Some(Sound::Confirm),
        // X let go on a game opened its details (`box_key`): as the press did before.
        Input::Release(Button::North) => Some(Sound::Confirm),
        // Y let go or held on the Lens cleared filters (`curator_page::ClearKey`): as the press did before.
        Input::Release(Button::West) => Some(Sound::Confirm),
        Input::Release(_) | Input::VolumeStep => None,
    }
}

static REFUSED: AtomicBool = AtomicBool::new(false);

/// The input being handled asked for something that can't be done: it gets the error sound.
pub fn refuse() {
    REFUSED.store(true, Ordering::Relaxed);
}

/// Whether [`refuse`] was called since the last time; clears it.
pub fn take_refused() -> bool {
    REFUSED.swap(false, Ordering::Relaxed)
}

/// What decides whether a sound may play at all.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Ctx {
    pub config: Config,
    /// A game is running (pocket-core, RetroArch or a standalone emulator).
    pub in_game: bool,
    /// The pause menu is up (the game switcher in a game opens over it).
    pub pause_menu: bool,
    /// Light or deep sleep, or powering off.
    pub asleep: bool,
}

/// Whether a UI sound may play now: switched on, awake, and not over a game being played.
pub fn allowed(ctx: &Ctx) -> bool {
    ctx.config.on && ctx.config.volume > 0 && !ctx.asleep && (!ctx.in_game || ctx.pause_menu)
}

/// Whether the speaker plays anything, from the sink's volume in percent and mute (`sleep::sink_volume`):
/// not when muted or at 0. Unknown (no pactl) counts as audible.
pub fn audible(sink: Option<(u32, bool)>) -> bool {
    !matches!(sink, Some((volume, muted)) if muted || volume == 0)
}

/// `audible`, but an unknown answer (`pactl` timed out or failed) takes the H700 volume worker's read of the codec's
/// own sink (`h700_volume::last_read_silent`) when it has one: at 0 % a stream opened on a guess keeps the codec's
/// speaker route, and its amplifier, powered while it is open (hiss and a pop at zero volume). A silent read stands
/// through a longer `pactl` outage, so menu sounds keep the codec closed. Without such a read (another sink, an old
/// audible one, after a sleep or a volume change), unknown stays audible as before.
pub fn audible_or_last_read(sink: Option<(u32, bool)>, last_read_silent: Option<bool>) -> bool {
    match (sink, last_read_silent) {
        (None, Some(silent)) => !silent,
        _ => audible(sink),
    }
}

/// Settings > Sounds: on or off, and how loud, separate from the system volume that games use.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Config {
    #[serde(default = "default_on")]
    pub on: bool,
    /// 1 to `MAX_VOLUME`.
    #[serde(default = "default_volume")]
    pub volume: u8,
}

pub const MAX_VOLUME: u8 = 10;

fn default_on() -> bool {
    true
}

fn default_volume() -> u8 {
    7
}

impl Default for Config {
    fn default() -> Self {
        Config { on: default_on(), volume: default_volume() }
    }
}

const CONFIG_FILE: &str = "sounds.json";

impl Config {
    pub fn load(data_dir: &Path) -> Self {
        crate::fsutil::read_json_or_backup(&data_dir.join(CONFIG_FILE)).unwrap_or_default()
    }

    pub fn save(&self, data_dir: &Path) {
        if let Err(e) = crate::fsutil::write_json(&data_dir.join(CONFIG_FILE), self) {
            eprintln!("ui-sound: can't save {CONFIG_FILE}: {e}");
        }
    }

    /// One step quieter (`delta` < 0) or louder, 1 to `MAX_VOLUME`.
    pub fn step(&mut self, delta: i32) {
        self.volume = (self.volume as i32 + delta.signum()).clamp(1, MAX_VOLUME as i32) as u8;
    }

    /// Left (`delta` < 0) or Right on the Menu sounds row: one step quieter or louder, with Off below the lowest step.
    /// Left at 10 % switches the sounds off, Right from Off switches them on at 10 % and goes on from there; Left at Off
    /// stays off.
    pub fn slide(&mut self, delta: i32) {
        match (self.on, delta.signum()) {
            (true, -1) if self.volume <= 1 => self.on = false,
            (false, 1) => {
                self.on = true;
                self.volume = 1;
            }
            (false, _) => {}
            (true, d) => self.step(d),
        }
    }

    /// "Off", or the volume as "30 %".
    pub fn label(&self) -> String {
        if self.on {
            format!("{}%", self.volume as u32 * 100 / MAX_VOLUME as u32)
        } else {
            "Off".into()
        }
    }

    /// Factor on the samples: 2.5 dB a step below the top, so the bottom step (-22.5 dB) is still
    /// audible and the default (7, -7.5 dB) puts the -1.5 dBFS samples at about -9 dBFS, near a game's level.
    pub fn gain(&self) -> f32 {
        if self.volume == 0 {
            return 0.0;
        }
        10f32.powf(-((MAX_VOLUME - self.volume.min(MAX_VOLUME)) as f32) * 2.5 / 20.0)
    }
}

/// The sample files' rate.
const WAV_RATE: u32 = 48_000;
/// The rate the UI's sounds are made at: the output's (`audio::out_rate`, 44.1 kHz on dArkOS).
pub fn rate() -> u32 {
    crate::audio::out_rate()
}
/// What the tests count in: they run with the default output.
#[cfg(test)]
const RATE: u32 = WAV_RATE;

/// The sounds the standalone player process can play (pause menu, save slot, screenshot shutter, CRT power-on).
#[cfg(any(feature = "player-sounds", test))]
const PLAYER_SOUNDS: [Sound; 9] = [
    Sound::Nav,
    Sound::Confirm,
    Sound::Back,
    Sound::Menu,
    Sound::Error,
    Sound::Shutter,
    Sound::CardIn,
    Sound::CrtOn,
    Sound::TvStatic,
];

/// The subset of WAVs embedded in the Android player library (`player-sounds` feature on Android non-handheld).
#[cfg(any(test, all(target_os = "android", not(feature = "handheld"), feature = "player-sounds")))]
#[inline(always)]
fn player_wav(sound: Sound) -> Option<&'static [u8]> {
    match sound {
        Sound::Nav => Some(include_bytes!("../assets/ui-sounds/nav.wav")),
        Sound::Confirm => Some(include_bytes!("../assets/ui-sounds/confirm.wav")),
        Sound::Back => Some(include_bytes!("../assets/ui-sounds/back.wav")),
        Sound::Menu => Some(include_bytes!("../assets/ui-sounds/menu.wav")),
        Sound::Error => Some(include_bytes!("../assets/ui-sounds/error.wav")),
        Sound::Shutter => Some(include_bytes!("../assets/ui-sounds/shutter.wav")),
        Sound::CardIn => Some(include_bytes!("../assets/ui-sounds/card-in.wav")),
        Sound::CrtOn => Some(include_bytes!("../assets/ui-sounds/crt-on.wav")),
        Sound::TvStatic => Some(include_bytes!("../assets/ui-sounds/tv-static.wav")),
        _ => None,
    }
}

/// The sample files, mono 16-bit 48 kHz WAV (`assets/ui-sounds/`, made with ElevenLabs sound effects or recorded from real
/// hardware, `SOURCES.md` there and NOTICE.md).
/// The menu ones are trimmed, faded in and out, and normalised to a peak of -1.5 dBFS (the nav tick -3 dBFS); the media
/// sounds are levelled to the same loudness (`prep_media_sounds.py`: -24.5 to -29 LUFS at their loudest, true peak at
/// most -1.5 dBTP). So the loudness of the whole set is decided by [`Config::gain`] alone.
///
/// Inlined so callers that only pass constant variants (such as `pocket-core`: Shutter, CrtOn, TvStatic) constant-fold
/// the match and drop the unused shelf/ritual WAVs from their binary; `player-sounds` restricts the embedded set to
/// [`PLAYER_SOUNDS`] for the Android player library as well.
#[inline(always)]
fn wav(sound: Sound) -> &'static [u8] {
    #[cfg(all(target_os = "android", not(feature = "handheld"), feature = "player-sounds"))]
    {
        player_wav(sound).unwrap_or(&[])
    }
    #[cfg(not(all(target_os = "android", not(feature = "handheld"), feature = "player-sounds")))]
    {
        match sound {
            Sound::Nav => include_bytes!("../assets/ui-sounds/nav.wav"),
            Sound::Confirm => include_bytes!("../assets/ui-sounds/confirm.wav"),
            Sound::Back => include_bytes!("../assets/ui-sounds/back.wav"),
            Sound::Menu => include_bytes!("../assets/ui-sounds/menu.wav"),
            Sound::Switcher => include_bytes!("../assets/ui-sounds/switcher.wav"),
            Sound::Error => include_bytes!("../assets/ui-sounds/error.wav"),
            Sound::Volume => include_bytes!("../assets/ui-sounds/volume.wav"),
            Sound::Shutter => include_bytes!("../assets/ui-sounds/shutter.wav"),
            Sound::Insert => include_bytes!("../assets/ui-sounds/seat.wav"),
            Sound::CaseOpen => include_bytes!("../assets/ui-sounds/case-open.wav"),
            Sound::BoxOpen => include_bytes!("../assets/ui-sounds/box-open.wav"),
            Sound::CartIn => include_bytes!("../assets/ui-sounds/cart-in.wav"),
            Sound::DiscIn => include_bytes!("../assets/ui-sounds/disc-in.wav"),
            Sound::DiscDrop => include_bytes!("../assets/ui-sounds/disc-drop.wav"),
            Sound::DiscShut => include_bytes!("../assets/ui-sounds/disc-shut.wav"),
            Sound::CardIn => include_bytes!("../assets/ui-sounds/card-in.wav"),
            Sound::CrtOn => include_bytes!("../assets/ui-sounds/crt-on.wav"),
            Sound::WrapTear => include_bytes!("../assets/ui-sounds/wrap-tear.wav"),
            Sound::HandheldCartIn => include_bytes!("../assets/ui-sounds/hh-cart-in.wav"),
            Sound::CartOut => include_bytes!("../assets/ui-sounds/cart-out.wav"),
            Sound::HandheldCartOut => include_bytes!("../assets/ui-sounds/hh-cart-out.wav"),
            Sound::CardOut => include_bytes!("../assets/ui-sounds/card-out.wav"),
            Sound::LidOpen => include_bytes!("../assets/ui-sounds/lid-open.wav"),
            Sound::UmdOpen => include_bytes!("../assets/ui-sounds/umd-open.wav"),
            Sound::UmdShut => include_bytes!("../assets/ui-sounds/umd-shut.wav"),
            Sound::NesSlide => include_bytes!("../assets/ui-sounds/nes-slide.wav"),
            Sound::NesPress => include_bytes!("../assets/ui-sounds/nes-press.wav"),
            Sound::NesDoorShut => include_bytes!("../assets/ui-sounds/nes-door-shut.wav"),
            Sound::JewelOpen => include_bytes!("../assets/ui-sounds/jewel-open.wav"),
            Sound::JewelShut => include_bytes!("../assets/ui-sounds/jewel-shut.wav"),
            Sound::DvdOpen => include_bytes!("../assets/ui-sounds/dvd-open.wav"),
            Sound::DvdShut => include_bytes!("../assets/ui-sounds/dvd-shut.wav"),
            Sound::TrayOpen => include_bytes!("../assets/ui-sounds/tray-open.wav"),
            Sound::TrayShut => include_bytes!("../assets/ui-sounds/tray-shut.wav"),
            Sound::TvStatic => include_bytes!("../assets/ui-sounds/tv-static.wav"),
            Sound::TvOff => include_bytes!("../assets/ui-sounds/tv-off.wav"),
            Sound::SwitchOn => include_bytes!("../assets/ui-sounds/switch-on.wav"),
            Sound::SwitchOff => include_bytes!("../assets/ui-sounds/switch-off.wav"),
            Sound::FloppyIn => include_bytes!("../assets/ui-sounds/floppy-in.wav"),
            Sound::Floppy525In => include_bytes!("../assets/ui-sounds/floppy525-in.wav"),
            Sound::TapeIn => include_bytes!("../assets/ui-sounds/tape-in.wav"),
        }
    }
}

/// The samples of `sound` (mono, `rate()`), at full UI volume.
pub fn synth(sound: Sound) -> Vec<i16> {
    synth_at(sound, rate())
}

/// [`synth`] at another sample rate, through the sinc resampler (`resample::convert_mono`): the output's on dArkOS, and the
/// core's when pocket-core mixes the shutter or the CRT sound into the game's own sound.
#[inline(always)]
pub fn synth_at(sound: Sound, rate: u32) -> Vec<i16> {
    decode_wav(wav(sound), rate)
}

fn decode_wav(bytes: &[u8], rate: u32) -> Vec<i16> {
    if bytes.len() < 12 {
        return Vec::new();
    }
    // The `data` chunk of a plain PCM file: after the 12-byte RIFF header, chunks of id + length.
    let mut at = 12;
    while at + 8 <= bytes.len() && &bytes[at..at + 4] != b"data" {
        at += 8 + u32::from_le_bytes([bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]]) as usize;
    }
    let data = bytes.get(at + 8..).unwrap_or(&[]);
    let pcm: Vec<i16> = data.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
    if rate == WAV_RATE || pcm.is_empty() {
        return pcm;
    }
    crate::resample::convert_mono(&pcm, WAV_RATE, rate)
}

// ---- playing ----------------------------------------------------------------------------------------------

const ALL: [Sound; 41] = [
    Sound::Nav,
    Sound::Confirm,
    Sound::Back,
    Sound::Menu,
    Sound::Switcher,
    Sound::Error,
    Sound::Volume,
    Sound::Shutter,
    Sound::Insert,
    Sound::CaseOpen,
    Sound::BoxOpen,
    Sound::CartIn,
    Sound::DiscIn,
    Sound::DiscDrop,
    Sound::DiscShut,
    Sound::CardIn,
    Sound::CrtOn,
    Sound::WrapTear,
    Sound::HandheldCartIn,
    Sound::CartOut,
    Sound::HandheldCartOut,
    Sound::CardOut,
    Sound::LidOpen,
    Sound::UmdOpen,
    Sound::UmdShut,
    Sound::NesSlide,
    Sound::NesPress,
    Sound::NesDoorShut,
    Sound::JewelOpen,
    Sound::JewelShut,
    Sound::DvdOpen,
    Sound::DvdShut,
    Sound::TrayOpen,
    Sound::TrayShut,
    Sound::TvStatic,
    Sound::TvOff,
    Sound::SwitchOn,
    Sound::SwitchOff,
    Sound::FloppyIn,
    Sound::Floppy525In,
    Sound::TapeIn,
];
/// The sounds the Retro style swaps for blips while `retro::on()`: the menu's own, in this order in the bank after [`ALL`].
const RETRO_SOUNDS: [Sound; 5] = [Sound::Nav, Sound::Confirm, Sound::Back, Sound::Menu, Sound::Error];

/// One note of a blip: pitch at its start and end in Hz (0 = a rest), length in ms, pulse width.
type Note = (f32, f32, f32, f32);

/// What the Retro style's blip of `sound` is made of, and the level it is normalised to: the RMS of its loudest 50 ms
/// ([`loudest_rms_db`]) in dBFS, 1.5 to 3 dB under the sample it replaces (`nav.wav` -18.6, `confirm.wav` -17.2, `back.wav`
/// -21.2, `menu.wav` -10.2, `error.wav` -19.2), so a blip is never louder than the sound it stands in for.
fn blip_notes(sound: Sound) -> Option<(&'static [Note], f32)> {
    Some(match sound {
        // A single short tick, one small step up.
        Sound::Nav => (&[(1320.0, 1320.0, 14.0, 0.5), (1760.0, 1760.0, 16.0, 0.5)], -20.5),
        // Two steps up (a fifth).
        Sound::Confirm => (&[(880.0, 880.0, 34.0, 0.5), (1320.0, 1320.0, 42.0, 0.5)], -19.0),
        // Two steps down.
        Sound::Back => (&[(1320.0, 1320.0, 34.0, 0.5), (880.0, 880.0, 42.0, 0.5)], -23.0),
        // A rising sweep on a thin pulse.
        Sound::Menu => (&[(440.0, 1320.0, 100.0, 0.25)], -13.0),
        // A low double blip.
        Sound::Error => (&[(196.0, 196.0, 42.0, 0.5), (0.0, 0.0, 22.0, 0.5), (196.0, 196.0, 46.0, 0.5)], -21.0),
        _ => return None,
    })
}

/// The Retro blip for `sound`, mono at [`rate`], or `None` for a sound with no blip. Synthesised here, nothing sampled: a
/// pulse wave with a pitch step or sweep, 1 ms attack and a 6 ms release on every note (no clicks), a decay across each
/// note, two one-pole low-passes at 7 kHz so it is not harsh, scaled to the level in [`blip_notes`].
pub fn blip(sound: Sound) -> Option<Vec<i16>> {
    let (notes, target_db) = blip_notes(sound)?;
    let rate = rate() as f32;
    let (mut phase, mut lp1, mut lp2) = (0.0f32, 0.0f32, 0.0f32);
    let a = 1.0 - (-2.0 * std::f32::consts::PI * 7000.0 / rate).exp();
    let mut out: Vec<f32> = Vec::new();
    for &(f0, f1, ms, duty) in notes {
        let n = (ms * rate / 1000.0).round() as usize;
        let (att, rel) = ((rate / 1000.0) as usize, (rate * 0.006) as usize);
        for i in 0..n {
            let t = i as f32 / n as f32;
            let hz = f0 + (f1 - f0) * t;
            let raw = if hz > 0.0 {
                phase = (phase + hz / rate).fract();
                if phase < duty { 1.0 } else { -1.0 }
            } else {
                0.0
            };
            let env = (i as f32 / att as f32).min(1.0) * ((n - i) as f32 / rel as f32).min(1.0) * (1.0 - 0.35 * t);
            lp1 += a * (raw * env - lp1);
            lp2 += a * (lp1 - lp2);
            out.push(lp2);
        }
    }
    // The low-pass rings out a little past the last note: a short tail, faded to zero.
    let tail = (rate * 0.002) as usize;
    let last = out.last().copied().unwrap_or(0.0);
    for i in 0..tail {
        out.push(last * (1.0 - (i + 1) as f32 / tail as f32));
    }
    let rms = loudest_rms_db(&out.iter().map(|v| (v * 32767.0).round() as i16).collect::<Vec<_>>());
    let k = 10f32.powf((target_db - rms) / 20.0);
    Some(out.iter().map(|v| (v * 32767.0 * k).round().clamp(-32767.0, 32767.0) as i16).collect())
}

/// RMS in dBFS of the loudest 50 ms of `pcm` (a shorter sound counts as padded with silence to 50 ms): what a short
/// sound sounds as loud as. Used to level the blips against the sample files.
pub fn loudest_rms_db(pcm: &[i16]) -> f32 {
    let w = rate() as usize / 20;
    let sq: Vec<f64> = pcm.iter().map(|v| (*v as f64 / 32768.0).powi(2)).collect();
    let mut sum: f64 = sq.iter().take(w).sum();
    let mut best = sum;
    for i in w..sq.len() {
        sum += sq[i] - sq[i - w];
        best = best.max(sum);
    }
    (10.0 * (best.max(1e-12) / w as f64).log10()) as f32
}

/// Index in the mixer's bank: [`ALL`] first, then the blips ([`RETRO_SOUNDS`]). The blip's when `retro` and it has one.
fn bank_index(sound: Sound, retro: bool) -> usize {
    if retro {
        if let Some(k) = RETRO_SOUNDS.iter().position(|s| *s == sound) {
            return ALL.len() + k;
        }
    }
    ALL.iter().position(|s| *s == sound).unwrap_or(0)
}

/// The longest a sound may be asked to wait ([`play_after`]): a launch's whole sequence fits.
const MAX_AFTER: Duration = Duration::from_secs(3);
/// How long the output stays open after the last sound, writing silence: moving through a list then
/// costs no reopening, and an idle shelf keeps no stream (and no PipeWire graph) running.
const KEEP_OPEN: Duration = Duration::from_secs(2);
/// How long after the last press the output stays warm while pocket-ui is in front and awake ([`keep_warm`], asked by
/// main.rs every turn of its loop). On the H700 handhelds opening it costs 100 to 220 ms (PipeWire's stream setup) and a
/// speaker sink suspended after 5 s of quiet up to 0.84 s more, against a picture that moves 15 to 40 ms after the press:
/// with a lease of 2 s every press after a short pause clicked late, and the menus felt slow there (a hand test, 15.11.2026;
/// the Brick plays to the chip's dmix and opens at once). A minute covers reading a page between presses; a menu left alone
/// still closes the stream, so an idle shelf keeps no silent PipeWire graph running. Warm costs about 0.7 % of a core.
/// Not for a stream that goes straight to the sound chip ([`warm_until`]).
pub const WARM_LEASE: Duration = Duration::from_secs(60);

/// Whether a press `since` ago still keeps the output warm ([`WARM_LEASE`]).
pub fn warm_lease_holds(since: Duration) -> bool {
    since < WARM_LEASE
}

/// Until when the output stays warm after the input at `last_input`; None once it may close. [`WARM_LEASE`], but only
/// [`KEEP_OPEN`] where the stream goes straight to the sound chip (`audio_route::native_alsa_host` on its own speaker or
/// headphone jack). There is no PipeWire stream to set up and no sink to wake there, and an open stream has a price: the
/// chip's speaker amplifier stays powered for as long as it is open, also through silence, and on an H700 its noise
/// (charger, radio) can be heard at every volume. Bluetooth, HDMI and USB sound on those hosts keep the full lease: they are
/// slow to open, and nothing plays on the chip then.
pub fn warm_until(last_input: Instant, now: Instant) -> Option<Instant> {
    warm_until_for(last_input, now, straight_to_chip)
}

/// [`warm_until`] with the answer to "does the stream go straight to the chip" given; asked only when it matters.
fn warm_until_for(last_input: Instant, now: Instant, to_chip: impl FnOnce() -> bool) -> Option<Instant> {
    let since = now.saturating_duration_since(last_input);
    if !warm_lease_holds(since) {
        return None;
    }
    let lease = if to_chip() { KEEP_OPEN } else { WARM_LEASE };
    (since < lease).then(|| last_input + lease)
}

/// Whether pocket-ui's stream plays on the sound chip itself: no PipeWire on this host, and the sound on neither
/// Bluetooth, HDMI nor USB. Asked every turn of the event loop, so the route files are read at most every `ROUTE_CHECK`.
fn straight_to_chip() -> bool {
    #[cfg(all(target_os = "linux", feature = "brick"))]
    if crate::audio_route::native_alsa_host() {
        static LAST: std::sync::Mutex<Option<(Instant, bool)>> = std::sync::Mutex::new(None);
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, chip)) = *last {
            if at.elapsed() < ROUTE_CHECK {
                return chip;
            }
        }
        // BaseOS and PaperPlane name the output they want; the Brick has its route file, dArkOS nothing but the chip.
        let chip = match crate::audio_target::active_target() {
            Some(target) => target == crate::audio_target::AudioTarget::Codec,
            None => !crate::audio_route::route_file_host() || crate::audio_route::brick_route().is_none(),
        };
        *last = Some((Instant::now(), chip));
        return chip;
    }
    false
}

/// Frames per write: 2.7 ms at 48 kHz, how soon a new sound can start while the output is open.
const CHUNK_FRAMES: usize = 128;
/// PipeWire's quantum while the output is open on the shelf (`POCKETUI_SOUND_QUANTUM`, 0 keeps ROCKNIX's 1024).
/// 256 is what pocket-core uses for games on this device without underruns (`audio::GAME_QUANTUM`).
const SHELF_QUANTUM: u32 = 256;
/// More at once is noise; the oldest one makes room.
const MAX_VOICES: usize = 4;
/// Ticks while a direction is held (about 14 a second) keep at least this far apart.
const TICK_GAP_MS: u64 = 40;
/// The mute state read before opening the output is trusted this long.
const MUTE_FRESH: Duration = Duration::from_millis(1500);

/// How the mixer keeps its mute answer up to date.
#[derive(Clone, Copy)]
struct MuteCheck {
    /// An answer is trusted this long.
    fresh: Duration,
    /// Whether a warm output asks again each time the answer gets old, without a sound to play. If not, only an opening
    /// (or [`recheck_mute`]) asks.
    while_warm: fn() -> bool,
}

impl From<Duration> for MuteCheck {
    fn from(fresh: Duration) -> Self {
        MuteCheck { fresh, while_warm: || true }
    }
}

/// The repeated look is there to let PipeWire suspend a muted sink. Without PipeWire it stays only where the answer is a
/// file (`system_ctl::state_file_sink`); on dArkOS and PaperPlane each look runs a shell script, on dArkOS with `amixer`, twice, and on
/// the chip the short lease ([`warm_until`]) closes the stream anyway.
fn mute_check_while_warm() -> bool {
    #[cfg(all(target_os = "linux", feature = "brick"))]
    return !crate::audio_route::native_alsa_host() || crate::system_ctl::state_file_sink().is_some();
    #[cfg(not(all(target_os = "linux", feature = "brick")))]
    true
}

/// After the output couldn't be opened, the next try.
const RETRY_OPEN: Duration = Duration::from_secs(5);
/// A closed warm stream polls a pending mute answer without waiting for another UI event.
const MUTE_PENDING: Duration = Duration::from_millis(100);
/// Sounds wait for a mute answer (`held`): looked for this often, so the first sound after unmuting is late by what the check
/// takes, not by a poll interval (the first Odin run: 100 ms with `MUTE_PENDING`).
const HELD_POLL: Duration = Duration::from_millis(2);

enum Msg {
    /// Which sound, how loud, whether a game runs, when the UI thread asked (for the numbers `POCKETUI_SOUND_DEBUG`
    /// prints), and how long after that it starts.
    Play(Sound, f32, bool, Instant, Duration),
    /// Cut, close, and leave the shelf: true gives ROCKNIX's quantum back (`stop_for`).
    Stop(bool),
    /// What waits for its moment won't be played: the launch animation was skipped (`forget_waiting`).
    ForgetWaiting,
    /// A game is starting: what plays ends, then the output closes; true to give PipeWire's quantum back then.
    CloseWhenDone(bool),
    /// A game ended and its quantum goes back (`game_ended`): through the quantum thread, in order with the shelf's.
    GameEnded,
    /// pocket-ui is in front with the screen on and sounds on (`keep_warm`): the output opens now and stays open.
    Warm(bool),
    /// Nothing came in while a mute answer was due for sounds that wait for it (`held`): look at the answer.
    Poll,
    /// The system volume or mute state changed: drop any cached mute answer and check fresh right away.
    Recheck,
    /// The handheld is entering sleep/suspend: cut and close the audio stream immediately and reply once closed.
    CloseForSleep(SyncSender<()>),
}

/// Whether this device never changes PipeWire's quantum (`Model::fixed_audio_quantum`, the RG556), or has no PipeWire at
/// all (`audio_route::native_alsa_host`: the Brick, BaseOS, dArkOS), where every quantum ask or `pw-metadata` look would
/// only cost a failed helper and a wait.
fn fixed_quantum() -> bool {
    #[cfg(all(target_os = "linux", feature = "brick"))]
    if crate::audio_route::native_alsa_host() {
        return true;
    }
    #[cfg(target_os = "linux")]
    { crate::device::current().model.is_some_and(|m| m.fixed_audio_quantum()) }
    #[cfg(not(target_os = "linux"))]
    { false }
}

/// Configured shelf quantum: fixed-quantum devices enforce 0 before `POCKETUI_SOUND_QUANTUM`.
fn configured_shelf_quantum(fixed: bool, env_override: Option<u32>) -> Option<u32> {
    if fixed { Some(0) } else { env_override }
}

/// The quantum to lower PipeWire to while the output is open, if at all: on the shelf only (in a game
/// pocket-core already holds its own), and not when `configured` is 0.
fn shelf_quantum(in_game: bool, configured: Option<u32>) -> Option<u32> {
    let q = configured.unwrap_or(SHELF_QUANTUM);
    (!in_game && q > 0).then_some(q)
}

/// What the quantum thread is asked to do, in order.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Q {
    /// On the shelf (a sound outside a game): the graph runs at this quantum from now on (on the speaker), also while
    /// no sound plays, so it never changes under a sound.
    Shelf(u32),
    /// A game or an app starts: the shelf's quantum is off until it is back; true gives ROCKNIX's back (announced),
    /// false leaves the quantum to the game (a pocket-core game sets the same 256; pocket-ui gives it back at its end,
    /// `GameEnded`).
    Leave(bool),
    /// A game ended (pocket-core may have died before putting ROCKNIX's back): ROCKNIX's quantum back, then the shelf's
    /// at once if given, before the first sound on the shelf.
    GameEnded(Option<u32>),
    /// `watch_quantum` saw the graph forced to this: someone else changed it (ROCKNIX's wake script, a late restore).
    Seen(u32),
}

/// Before the quantum goes up the shelf's stream takes the longer buffer (`ui_ring`): `RAISING` is set, the mixer
/// reopens within a chunk, and only then does the quantum change. A short buffer under a 1024 cycle for even one
/// cycle is a gap.
const RAISE_LEAD: Duration = Duration::from_millis(25);
/// A quantum seen other than the shelf's is set again at most this often (ROCKNIX's script writes 1023, then 1024).
const REASSERT_EVERY: Duration = Duration::from_millis(300);

/// The only place pocket-ui changes PipeWire's quantum (pocket-core's `audio_route` sets it for its own game), on a
/// thread of its own: `pw-metadata` and ROCKNIX's `quantum` script take tens of milliseconds, which must not stand
/// between two sounds, and one thread keeps the order (2026-10-28: the restore after a game ran on a thread of its own
/// and could land after the shelf's 256). The shelf's quantum holds while pocket-ui is on the shelf, not only while a
/// sound plays: a quantum that changes under a sound leaves a part of a cycle out (the first click after quiet, measured
/// in scripts/audio-bench `ui-guest`, whatever the buffer). What `watch_quantum` sees is the truth: a change by someone
/// else is set right again. On a Bluetooth sink ROCKNIX's quantum stays (`audio_route`: the small one only crackles
/// there and shortens nothing); whether it is Bluetooth is asked here, and PipeWire only when a Bluetooth link exists.
fn quantum_worker() -> SyncSender<Q> {
    quantum_worker_with(crate::audio_route::Real, &RAISING)
}

fn quantum_worker_with<S: crate::audio_route::System>(sys: S, raising: &'static AtomicBool) -> SyncSender<Q> {
    quantum_worker_flags(
        sys,
        raising,
        &CHANGING,
        &FORCED_QUANTUM,
        &VOICES,
        RouteWatch { bluetooth: &ON_BLUETOOTH, shelf_requested: &SHELF_REQUESTED, every: crate::audio_route::CHECK_EVERY },
    )
}

struct RouteWatch {
    bluetooth: &'static AtomicBool,
    shelf_requested: &'static AtomicBool,
    every: Duration,
}

/// [`quantum_worker_with`] with the flags it sets and reads given (the tests' own).
fn quantum_worker_flags<S: crate::audio_route::System>(
    sys: S,
    raising: &'static AtomicBool,
    changing: &'static AtomicBool,
    seen: &'static AtomicU32,
    voices: &'static AtomicBool,
    route: RouteWatch,
) -> SyncSender<Q> {
    let (tx, rx) = sync_channel::<Q>(32);
    let _ = std::thread::Builder::new().name("ui-sound-quantum".into()).spawn(move || {
        // The shelf's quantum while on the shelf.
        let mut shelf: Option<u32> = None;
        // This thread forced the quantum and has to put ROCKNIX's back when leaving the shelf.
        let mut forced = false;
        let mut last_reassert: Option<Instant> = None;
        // Once at the start, so the first sound already gets the right buffer (`ui_ring`).
        let speaker = |sys: &S| {
            let speaker = crate::audio_route::current(sys) == crate::audio_route::Output::Speaker;
            route.bluetooth.store(!speaker, Ordering::Relaxed);
            speaker
        };
        speaker(&sys);
        let raise = |sys: &S, shelf_only: bool| {
            raising.store(true, Ordering::Relaxed);
            std::thread::sleep(RAISE_LEAD);
            // stop_for revokes periodic work before the launch prepares or spawns the game's own keeper. Check
            // again after the lead/wait: a route query can have begun while the UI was still on the shelf.
            let apply = !shelf_only || route.shelf_requested.load(Ordering::SeqCst);
            if apply { sys.restore(); }
            raising.store(false, Ordering::Relaxed);
            apply
        };
        let lower = |sys: &S, frames: u32, forced: &mut bool, shelf_only: bool| {
            if speaker(sys) && (!shelf_only || route.shelf_requested.load(Ordering::SeqCst)) {
                *forced |= sys.force(frames);
            }
        };
        // A change: new sounds wait from now (`CHANGING`), the ones playing are let end (`QUIET_WAIT`), then the change,
        // until `watch_quantum` has seen `to` (or `SEEN_WAIT` has passed: no pw-metadata).
        let change = |to: Option<u32>, work: &mut dyn FnMut()| {
            changing.store(true, Ordering::Relaxed);
            let t0 = Instant::now();
            while voices.load(Ordering::Relaxed) && t0.elapsed() < QUIET_WAIT {
                std::thread::sleep(Duration::from_millis(2));
            }
            work();
            let t0 = Instant::now();
            while to.is_some_and(|q| seen.load(Ordering::Relaxed) != q) && t0.elapsed() < SEEN_WAIT {
                std::thread::sleep(Duration::from_millis(2));
            }
            changing.store(false, Ordering::Relaxed);
        };
        let mut route_due = Instant::now() + route.every;
        loop {
            // A warm stream may stay open for hours: a new default sink need not change the graph's quantum or
            // send a mixer command. Follow the route here, on the worker, even when nobody touches the shelf.
            let cmd = match rx.recv_timeout(route_due.saturating_duration_since(Instant::now())) {
                Ok(cmd) => Some(cmd),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            };
            let asked = cmd.is_some_and(|q| !matches!(q, Q::Seen(_)));
            if let Some(cmd) = cmd {
                match cmd {
                    Q::Shelf(frames) => {
                        if shelf != Some(frames) && route.shelf_requested.load(Ordering::SeqCst) {
                            change(Some(frames), &mut || lower(&sys, frames, &mut forced, true));
                            if route.shelf_requested.load(Ordering::SeqCst) {
                                shelf = Some(frames);
                            }
                        }
                    }
                    Q::Leave(restore) => {
                        shelf = None;
                        if std::mem::take(&mut forced) && restore {
                            raise(&sys, false);
                        }
                    }
                    // The shelf's quantum already runs (a pocket-core game's 256, which pocket-ui puts back, not
                    // pocket-core: `POCKET_CORE_QUANTUM_OWNER`): nothing to change, so nothing changes under a sound.
                    Q::GameEnded(Some(f)) if seen.load(Ordering::Relaxed) == f && speaker(&sys) => {
                        shelf = Some(f);
                        forced = true;
                    }
                    Q::GameEnded(frames) => {
                        shelf = frames;
                        change(frames, &mut || {
                            raise(&sys, false);
                            forced = false;
                            if let Some(f) = frames {
                                lower(&sys, f, &mut forced, false);
                            }
                        });
                    }
                    Q::Seen(q) => {
                        let off = shelf.is_some_and(|f| f != q) && !raising.load(Ordering::Relaxed);
                        if off && route.shelf_requested.load(Ordering::SeqCst) && last_reassert.is_none_or(|t| t.elapsed() > REASSERT_EVERY) {
                            last_reassert = Some(Instant::now());
                            if let Some(f) = shelf {
                                change(Some(f), &mut || lower(&sys, f, &mut forced, true));
                            }
                        }
                    }
                }
            }
            // The mixer marked the request as a change when it sent it (its `ask`): done now, whatever was done.
            if asked {
                changing.store(false, Ordering::Relaxed);
            }
            if Instant::now() >= route_due {
                route_due = Instant::now() + route.every;
                if let Some(frames) = shelf.filter(|_| route.shelf_requested.load(Ordering::SeqCst)) {
                    let on_speaker = speaker(&sys);
                    if on_speaker && !forced {
                        change(Some(frames), &mut || lower(&sys, frames, &mut forced, true));
                    } else if !on_speaker && forced {
                        change(None, &mut || {
                            if raise(&sys, true) { forced = false; }
                        });
                    }
                }
            }
        }
    });
    tx
}

/// The quantum PipeWire is forced to (`clock.force-quantum`), as last seen: `u32::MAX` while unknown (no
/// `pw-metadata`, not read yet), 0 when nothing forces one.
static FORCED_QUANTUM: AtomicU32 = AtomicU32::new(u32::MAX);
/// The quantum thread is about to raise the quantum (`RAISE_LEAD`).
static RAISING: AtomicBool = AtomicBool::new(false);
/// The quantum thread is changing the quantum and its change hasn't been seen yet: a new sound waits (`CHANGE_WAIT`)
/// instead of playing through it. PipeWire leaves a part of a cycle out of whatever plays while the quantum changes,
/// whatever the buffer (scripts/audio-bench `ui-guest`: the click at a game's end).
static CHANGING: AtomicBool = AtomicBool::new(false);
/// How long a change waits for the sounds that play to end (`VOICES`), and how long it waits to be seen.
const QUIET_WAIT: Duration = Duration::from_millis(500);
const SEEN_WAIT: Duration = Duration::from_millis(250);
/// How long a sound waits for a quantum change at most: the sounds before it, then the change.
const CHANGE_WAIT: Duration = Duration::from_millis(900);
/// The longest a sound waits for a USB card's mixer (`mixer_settled`): the `volume` helper runs some twenty small programs
/// for it. Later than this a click no longer belongs to its press, and it is dropped.
const SETTLE_WAIT: Duration = Duration::from_millis(1500);
/// The mixer has sounds playing: a quantum change waits for them (`QUIET_WAIT`), so it never lands under one.
static VOICES: AtomicBool = AtomicBool::new(false);

/// `clock.force-quantum`'s value in a line of `pw-metadata [-m] -n settings 0 clock.force-quantum`:
/// `update: id:0 key:'clock.force-quantum' value:'256' type:''`.
fn forced_quantum_of(line: &str) -> Option<u32> {
    if !line.contains("key:'clock.force-quantum'") {
        return None;
    }
    line.split("value:'").nth(1)?.split('\'').next()?.parse().ok()
}

/// The monitor belongs to its reader thread. Otherwise a quiet PipeWire graph leaves an orphan
/// after a snapshot exits, including any build-lock descriptors that process inherited.
fn quantum_watch_command(program: &std::ffi::OsStr) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    cmd.args(["-m", "-n", "settings", "0", "clock.force-quantum"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    #[cfg(target_os = "linux")]
    crate::control::die_with_parent(&mut cmd);
    cmd
}

/// Follows `clock.force-quantum` into `FORCED_QUANTUM`, whoever changes it: pocket-core for its game, the shelf,
/// ROCKNIX's wake script, a standalone emulator. `pw-metadata -m` prints the value at once and every change after,
/// blocking in between (no polling). When it ends (PipeWire restarted) the value is unknown until it runs again.
fn watch_quantum(tell: SyncSender<Q>) {
    let _ = std::thread::Builder::new().name("ui-sound-graph".into()).spawn(move || loop {
        let child = quantum_watch_command(std::ffi::OsStr::new("pw-metadata")).spawn();
        let Ok(mut child) = child else {
            // No PipeWire tools (a desktop without them): unknown, so the longer buffer, which is right everywhere.
            return;
        };
        if let Some(out) = child.stdout.take() {
            use std::io::BufRead;
            for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                if let Some(q) = forced_quantum_of(&line) {
                    FORCED_QUANTUM.store(q, Ordering::Relaxed);
                    let _ = tell.try_send(Q::Seen(q));
                }
            }
        }
        let _ = child.wait();
        FORCED_QUANTUM.store(u32::MAX, Ordering::Relaxed);
        std::thread::sleep(Duration::from_secs(2));
    });
}

/// The mute check on a thread of its own: its answer comes back on the returned channel.
fn check_audible() -> Receiver<bool> {
    check_audible_from(|| {
        let sink = crate::platform::sink_volume();
        // Read the H700 worker's fallback only after `sink_volume()` failed, so a slow `pactl` timeout or sink switch
        // never reuses a value that went stale or switched to Bluetooth/USB/HDMI while `pactl` was running.
        #[cfg(any(target_os = "linux", target_os = "emscripten", all(target_os = "android", feature = "handheld")))]
        let last_read = if sink.is_none() { crate::h700_volume::last_read_silent() } else { None };
        #[cfg(not(any(target_os = "linux", target_os = "emscripten", all(target_os = "android", feature = "handheld"))))]
        let last_read = None;
        (sink, last_read)
    })
}

/// Forgets the H700 worker's last read of the sink (`h700_volume::forget_read`), where there is one.
fn forget_fallback() {
    #[cfg(any(target_os = "linux", target_os = "emscripten", all(target_os = "android", feature = "handheld")))]
    crate::h700_volume::forget_read();
}

/// `check_audible` over any reader of the sink and of the H700 worker's last read (`audible_or_last_read`).
fn check_audible_from(read: impl FnOnce() -> (Option<(u32, bool)>, Option<bool>) + Send + 'static) -> Receiver<bool> {
    let (tx, rx) = sync_channel(1);
    let _ = std::thread::Builder::new().name("ui-sound-mute".into()).spawn(move || {
        let (sink, last_read) = read();
        let _ = tx.send(audible_or_last_read(sink, last_read));
    });
    rx
}

static TX: OnceLock<SyncSender<Msg>> = OnceLock::new();
/// The sound went to Bluetooth when the quantum thread last asked (at the start and with every opening outside a game).
static ON_BLUETOOTH: AtomicBool = AtomicBool::new(false);
/// Revoked synchronously before a game starts; delayed route polls must not restore over its audio keeper.
static SHELF_REQUESTED: AtomicBool = AtomicBool::new(true);

/// The ALSA buffer for the shelf's stream (`audio::Ring`): short only while the graph is seen forced to a quantum of
/// 256 or less (`FORCED_QUANTUM`) and isn't about to go up (`raising`). A short buffer under a 1024-frame cycle leaves
/// part of every cycle empty: menu sounds "a bit distorted and quiet" on headphones (2026-10-27), and "distorted for a
/// while" after a standalone game (2026-10-28), when the stream had been opened in its pause menu on the belief that
/// any game holds 256 and stayed open on the shelf. What is seen decides, not what anyone believes.
fn ui_ring(bluetooth: bool, forced: u32, raising: bool) -> crate::audio::Ring {
    if !bluetooth && !raising && (1..=256).contains(&forced) {
        crate::audio::Ring::Short
    } else {
        crate::audio::Ring::Cycle
    }
}
static LAST_TICK_MS: AtomicU64 = AtomicU64::new(0);

/// Starts the mixer thread, which renders all sounds right away. `play` starts it too; calling this at
/// start-up keeps the rendering off the first sound.
pub fn start() {
    TX.get_or_init(|| {
        let (tx, rx) = sync_channel(16);
        #[cfg(test)]
        let test_gain = crate::audio::current_test_gain_state();
        if let Err(e) = std::thread::Builder::new().name("ui-sound".into()).spawn(move || {
            #[cfg(test)]
            let _test_gain = crate::audio::bind_test_gain_state(test_gain);
            mixer(rx);
        }) {
            eprintln!("ui-sound: no mixer thread: {e}");
        }
        tx
    });
}

/// Plays `sound` if [`allowed`] in `ctx`, at its UI volume. Returns at once.
pub fn play(sound: Sound, ctx: &Ctx) -> bool {
    play_after(sound, ctx, Duration::ZERO, 0.0)
}

/// [`play`], `after` from now (at most `MAX_AFTER`) and `db` louder (below 0: quieter) than the UI volume: queued at
/// once, the mixer thread starts it on time (to a chunk, 2.7 ms) and keeps the output open for it.
pub fn play_after(sound: Sound, ctx: &Ctx, after: Duration, db: f32) -> bool {
    if HELD.load(Ordering::SeqCst) || !allowed(ctx) || (is_case_sound(sound) && !crate::cozy_extras::on(crate::cozy_extras::Extra::CaseSounds)) {
        return false;
    }
    if matches!(sound, Sound::Nav | Sound::Volume) {
        static START: OnceLock<Instant> = OnceLock::new();
        // Offset by a second so that 0 means "no tick yet".
        let now = START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1000;
        if now < LAST_TICK_MS.load(Ordering::Relaxed) + TICK_GAP_MS {
            return false;
        }
        LAST_TICK_MS.store(now, Ordering::Relaxed);
    }
    start();
    // A frame dump's sound track (POCKETUI_FRAME_DUMP): the sound by frame, as it would play at any speaker volume.
    crate::frame_dump::event(|| format!("sound {sound:?} {} {db}", after.min(MAX_AFTER).as_millis()));
    let gain = ctx.config.gain() * 10f32.powf(db.min(0.0) / 20.0);
    TX.get().is_some_and(|tx| tx.try_send(Msg::Play(sound, gain, ctx.in_game, Instant::now(), after.min(MAX_AFTER))).is_ok())
}

static HELD: AtomicBool = AtomicBool::new(false);

/// A film or music has the sound, from before its player starts until it is gone: no sound of ours plays, whoever asks, the
/// ones waiting are dropped, and the output is not kept open. Where one stream holds the chip ours is closed when this returns
/// ([`release_chip_for_game`]): the key's own click kept it for [`KEEP_OPEN`], longer than a player tries to open it.
pub fn hold(on: bool) {
    if !HELD.swap(on, Ordering::SeqCst) && on {
        forget_waiting();
        keep_warm(false);
        release_chip_for_game();
    }
}

static PLAYED: AtomicBool = AtomicBool::new(false);

/// The input being handled played its own sound already (X opening a case, A starting the launch's sounds): the
/// generic one for it ([`sound_for`]) stays out.
pub fn played() {
    PLAYED.store(true, Ordering::Relaxed);
}

/// Whether [`played`] was called since the last time; clears it.
pub fn take_played() -> bool {
    PLAYED.swap(false, Ordering::Relaxed)
}

/// Plays `sound` over a game that runs: [`play`] refuses sounds there (in a game only the pause menu makes them), but
/// the shutter answers the player's own key press (`screenshot`). Same switch and volume (`config`) as every UI sound.
pub fn play_over_game(sound: Sound, config: Config) -> bool {
    play(sound, &Ctx { config, in_game: true, pause_menu: true, asleep: false })
}

/// A game is starting while a sound of its start plays (the insert click): the output closes once it has ended. A game
/// of pocket-core's keeps the quantum the output lowered (`restore_quantum` false): it sets the same one itself, and
/// giving it back now could undo pocket-core's own after it was set. pocket-ui gives it back when the game ends.
pub fn close_when_done(restore_quantum: bool) {
    if let Some(tx) = TX.get() {
        if tx.try_send(Msg::CloseWhenDone(restore_quantum)).is_err() {
            // A full queue: the close goes ahead of it instead of being lost (the game wants the device).
            CLOSE_FIRST.ask(restore_quantum, None);
        }
    }
}

/// Whether pocket-ui is actively being browsed, awake with sounds on: the output stays open between presses.
/// The app revokes this lease some time after the last press ([`warm_until`]), so an idle shelf keeps no silent audio stream. Opening it costs 20 to 60 ms on a
/// Mini V2 and 100 to 220 ms on an H700 (PipeWire's stream setup), and a speaker sink suspended after 5 s of quiet takes
/// up to 0.8 s more to wake there (scripts/ui-sounds `ui_open_bench`). Called every turn of the event loop; only a
/// change is sent. A press after a longer rest reopens the output on the sound thread.
static WARM: AtomicBool = AtomicBool::new(false);

pub fn keep_warm(warm: bool) {
    let warm = warm && !HELD.load(Ordering::SeqCst);
    // Reconcile the route fence every turn, even without a Warm transition: a next game's missing ROM may have
    // returned to the shelf without game_ended, while sleep or Sounds Off must revoke periodic route work.
    SHELF_REQUESTED.store(warm, Ordering::SeqCst);
    if WARM.swap(warm, Ordering::Relaxed) != warm {
        start();
        if let Some(tx) = TX.get() {
            if tx.try_send(Msg::Warm(warm)).is_err() {
                // Full queue: asked again next turn.
                WARM.store(!warm, Ordering::Relaxed);
            }
        }
    }
}

const CLOSE_TIMEOUT: Duration = Duration::from_millis(250);
const EXCLUSIVE_CLOSE_TIMEOUT: Duration = Duration::from_millis(1000);

fn sleep_close_timeout(exclusive: bool) -> Duration {
    if exclusive { EXCLUSIVE_CLOSE_TIMEOUT } else { CLOSE_TIMEOUT }
}

/// Closes any open UI sound stream immediately before sleep or kernel suspend, waiting
/// for the mixer thread to drop its PCM handle so no ALSA stream stays open across `mem` suspend.
/// False when the mixer did not confirm the drop in time (logged): on BaseOS the stream would then still hold the chip.
pub fn close_for_sleep() -> bool {
    SHELF_REQUESTED.store(false, Ordering::SeqCst);
    WARM.store(false, Ordering::Relaxed);
    let Some(tx) = TX.get() else { return true };
    #[cfg(feature = "brick")]
    let exclusive = crate::audio_route::exclusive_pcm_host();
    #[cfg(not(feature = "brick"))]
    let exclusive = false;
    let wait = sleep_close_timeout(exclusive);
    let closed = close_for_sleep_on(tx, wait);
    if !closed {
        eprintln!("ui-sound: the output did not confirm its close within {} ms", wait.as_millis());
    }
    closed
}

/// A game starts or goes on and opens the sound chip next. Where one stream holds the chip
/// (`audio_route::exclusive_pcm_host`: BaseOS, no dmix) pocket-ui's stream is closed when this returns, warm or not, with
/// nothing waiting that would open it again: the input's own sound is left out ([`played`]) and queued sounds are
/// dropped. A stream left open for `KEEP_OPEN` made the game's sound, and its first frame with it, wait 2 s (EBUSY).
/// False, and nothing done, where a mixer shares the chip.
pub fn release_chip_for_game() -> bool {
    #[cfg(feature = "brick")]
    let exclusive = crate::audio_route::exclusive_pcm_host();
    #[cfg(not(feature = "brick"))]
    let exclusive = false;
    if exclusive {
        played();
        forget_waiting();
        if !close_for_sleep() {
            eprintln!("ui-sound: proceeding while audio output is still busy");
        }
    }
    exclusive
}

fn close_for_sleep_on(tx: &SyncSender<Msg>, wait: Duration) -> bool {
    close_for_sleep_with(tx, &CLOSE_FIRST, wait)
}

/// [`close_for_sleep_on`] with the mixer's own priority slot (`CloseFirst`): a queued play or a full queue never delays
/// or loses the close; it cuts ahead of what is queued and waits until the mixer drops the PCM handle.
fn close_for_sleep_with(tx: &SyncSender<Msg>, slot: &'static CloseFirst, wait: Duration) -> bool {
    let (ack_tx, ack_rx) = sync_channel(1);
    let id = slot.ask_acked(true, ack_tx);
    if matches!(tx.try_send(Msg::Poll), Err(std::sync::mpsc::TrySendError::Disconnected(_))) {
        slot.cancel(id);
        return true;
    }
    let closed = ack_rx.recv_timeout(wait).is_ok();
    if closed {
        slot.cancel(id);
    }
    closed
}

/// A close that must not wait behind queued sounds or be lost when the mixer's queue is full (16 messages: a stuck or
/// slow output): a game, a port or sleep needs the device, and on BaseOS (no dmix) one open stream holds the chip. The
/// mixer looks at it before every turn of its loop and before processing messages, closes, drops what was queued, and
/// answers every waiting caller only after the output is dropped.
struct CloseFirst {
    asked: std::sync::Mutex<ClosePending>,
}

struct ClosePending {
    next_id: u64,
    stop: Option<bool>,
    acked: Vec<(u64, bool, SyncSender<()>)>,
}

impl CloseFirst {
    const fn new() -> Self {
        CloseFirst {
            asked: std::sync::Mutex::new(ClosePending {
                next_id: 1,
                stop: None,
                acked: Vec::new(),
            }),
        }
    }

    /// `restore`: give ROCKNIX's quantum back (as `Msg::Stop`); `ack`: answered once the output is closed.
    fn ask(&self, restore: bool, ack: Option<SyncSender<()>>) {
        let mut pending = self.asked.lock().unwrap_or_else(|e| e.into_inner());
        match ack {
            Some(ack) => {
                let id = pending.next_id;
                pending.next_id = pending.next_id.wrapping_add(1).max(1);
                pending.acked.push((id, restore, ack));
            }
            None => {
                pending.stop = Some(pending.stop.unwrap_or(false) || restore);
            }
        }
    }

    fn ask_acked(&self, restore: bool, ack: SyncSender<()>) -> u64 {
        let mut pending = self.asked.lock().unwrap_or_else(|e| e.into_inner());
        let id = pending.next_id;
        pending.next_id = pending.next_id.wrapping_add(1).max(1);
        pending.acked.push((id, restore, ack));
        id
    }

    fn cancel(&self, id: u64) {
        let mut pending = self.asked.lock().unwrap_or_else(|e| e.into_inner());
        pending.acked.retain(|(entry_id, _, _)| *entry_id != id);
    }

    fn take(&self) -> Option<(bool, Vec<SyncSender<()>>)> {
        let mut pending = self.asked.lock().unwrap_or_else(|e| e.into_inner());
        if pending.stop.is_none() && pending.acked.is_empty() {
            return None;
        }
        let stop = pending.stop.take();
        let acked = std::mem::take(&mut pending.acked);
        let restore = stop.unwrap_or(false) || acked.iter().any(|(_, r, _)| *r);
        let acks = acked.into_iter().map(|(_, _, ack)| ack).collect();
        Some((restore, acks))
    }
}

/// The real mixer's slot.
static CLOSE_FIRST: CloseFirst = CloseFirst::new();

thread_local! {
    /// The slot this thread's mixer looks at (the real mixer: `CLOSE_FIRST`; tests: their own; none: never asked).
    static CLOSE_SLOT: std::cell::Cell<Option<&'static CloseFirst>> = const { std::cell::Cell::new(None) };
}

/// Drops any cached mute or zero-volume answer and starts a fresh check when the mixer is running.
/// Called on system volume changes so turning volume to zero closes an open stream right away and
/// immediate presses do not reuse an earlier audible answer.
pub fn recheck_mute() {
    if let Some(tx) = TX.get() {
        let _ = tx.try_send(Msg::Recheck);
    }
}

/// Cuts what is playing and closes the output now (a game or an app is starting and wants the device), and gives
/// ROCKNIX's quantum back.
pub fn stop() {
    stop_for(true);
}

/// [`stop`] for a game: `restore` false for pocket-core, which sets the shelf's 256 itself, so nothing changes under
/// the launch animation's click (pocket-ui gives it back when the game ends, `game_ended`).
pub fn stop_for(restore: bool) {
    crate::frame_dump::event(|| "sound stop".into());
    SHELF_REQUESTED.store(false, Ordering::SeqCst);
    if let Some(tx) = TX.get() {
        stop_on(tx, &CLOSE_FIRST, restore);
    }
}

/// Never waits on the UI thread; the queue holds 16 and the mixer empties it every chunk. A full one (a stuck output)
/// never loses the stop: it goes ahead of the queue (`CloseFirst`), so a game or an app still gets the device.
fn stop_on(tx: &SyncSender<Msg>, slot: &CloseFirst, restore: bool) {
    if tx.try_send(Msg::Stop(restore)).is_err() {
        slot.ask(restore, None);
    }
}

/// The launch animation was skipped: its sounds still waiting aren't played over the game. Never waits.
pub fn forget_waiting() {
    crate::frame_dump::event(|| "sound forget-waiting".into());
    if let Some(tx) = TX.get() {
        let _ = tx.try_send(Msg::ForgetWaiting);
    }
}

/// A game ended: ROCKNIX's quantum back (pocket-core sets it back itself, but may have died first). Through the
/// quantum thread, so the shelf's own quantum, asked for by the next sound, comes after it and not before.
pub fn game_ended() {
    SHELF_REQUESTED.store(true, Ordering::SeqCst);
    start();
    if fixed_quantum() {
        // Nobody changed it: no restore either (ROCKNIX's script writes 1023, then 1024: a change under the shelf's sounds).
        return;
    }
    match TX.get() {
        // Never waits on the UI thread: a full queue (a stuck mixer) falls back to the restore alone.
        Some(tx) if tx.try_send(Msg::GameEnded).is_ok() => {}
        _ => {
            std::thread::spawn(crate::audio::restore_quantum);
        }
    }
}

/// A sound being played: which one, how far, how loud, and how many frames of silence before it starts.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Voice {
    sound: usize,
    pos: usize,
    gain: f32,
    wait: usize,
    /// When it is to be heard: on Android its wait follows this until it starts (`keep_their_moment`).
    #[cfg(target_os = "android")]
    due: Instant,
}

/// The voices still waiting for their moment go; what has started plays out.
fn forget_unstarted(voices: &mut Vec<Voice>) {
    voices.retain(|v| v.pos >= v.wait);
}

/// The sounds still waiting start when they will be heard on time, whatever the output holds ahead by then and however
/// it started. Android's backend validates its timestamp against the actual queue on local Fast
/// outputs before returning this lead: a firmware reporting half a second for a small queue must
/// not make an insertion sound play before the cartridge reaches the console.
#[cfg(target_os = "android")]
fn keep_their_moment<O: MixerOutput>(voices: &mut [Voice], o: &mut O) {
    if voices.iter().all(|v| v.pos >= v.wait) {
        return;
    }
    let ahead = o.ahead_us() as u128;
    let now = Instant::now();
    for v in voices.iter_mut().filter(|v| v.pos < v.wait) {
        let left = v.due.saturating_duration_since(now).as_micros().saturating_sub(ahead);
        v.wait = v.pos + (left * rate() as u128 / 1_000_000) as usize;
    }
}

/// Fills `chunk` (interleaved stereo) with the voices and moves them on; finished ones are dropped.
/// Scales by the active sub-floor night volume gain and the active BaseOS digital route's gain
/// (`audio::output_gain_for`) so menu clicks stay silent before USB mixer init and scale on HDMI/softvol.
fn mix(chunk: &mut [i16], voices: &mut Vec<Voice>, bank: &[Vec<i16>]) {
    mix_with_gain(chunk, voices, bank, crate::audio::output_gain());
}

fn mix_with_gain(chunk: &mut [i16], voices: &mut Vec<Voice>, bank: &[Vec<i16>], night: f32) {
    for (i, frame) in chunk.chunks_exact_mut(2).enumerate() {
        let sum: f32 = voices
            .iter()
            .filter_map(|v| (v.pos + i).checked_sub(v.wait).and_then(|at| bank[v.sound].get(at)).map(|s| *s as f32 * v.gain))
            .sum();
        let scaled = if night >= 0.9999 { sum } else if night <= 0.0001 { 0.0 } else { sum * night };
        let s = scaled.round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        frame[0] = s;
        frame[1] = s;
    }
    if crate::audio::mono() {
        crate::audio::downmix_mono(chunk);
    }
    let frames = chunk.len() / 2;
    for v in voices.iter_mut() {
        v.pos += frames;
    }
    voices.retain(|v| v.pos < v.wait + bank[v.sound].len());
}

/// Gives the calling thread a better share of the CPU than the UI thread that draws the shelf: at a quantum of
/// 256 frames the output wants its next chunk within 5 ms, and a frame of the pull-out animation can take longer
/// than that. Nice -10, not a real-time class: a bug here must not be able to starve the system.
/// Best effort (it needs root, as on the device); true when it worked.
#[cfg(target_os = "linux")]
fn favour_this_thread() -> bool {
    // SAFETY: gettid and setpriority take and return plain integers.
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, MIXER_NICE) == 0
    }
}

#[cfg(not(target_os = "linux"))]
fn favour_this_thread() -> bool {
    false
}

#[cfg(target_os = "linux")]
const MIXER_NICE: libc::c_int = -10;

/// The mixer's stream operations, kept small so its real lifecycle can be tested with a silent in-memory sink.
trait MixerOutput {
    fn ring(&self) -> Option<crate::audio::Ring>;
    fn write(&mut self, samples: &[i16]) -> bool;
    fn name(&self) -> &'static str;
    fn latency_us(&mut self) -> u64;
    /// Actual backend-opened route key on route-file hosts (may differ from desired when a busy USB
    /// DAC fell back to `codec`). `None` means the backend opened the desired route.
    fn opened_route(&self) -> Option<Option<String>> {
        None
    }
    /// How far ahead of what is heard the next chunk will play.
    #[cfg(target_os = "android")]
    fn ahead_us(&mut self) -> u64 {
        self.latency_us()
    }
}

impl MixerOutput for crate::audio::Sink {
    fn ring(&self) -> Option<crate::audio::Ring> { self.ring() }
    fn write(&mut self, samples: &[i16]) -> bool { self.write(samples) }
    fn name(&self) -> &'static str { self.name() }
    fn latency_us(&mut self) -> u64 { self.latency_us() }
    #[cfg(all(target_os = "linux", feature = "brick"))]
    fn opened_route(&self) -> Option<Option<String>> { self.opened_route() }
    #[cfg(target_os = "android")]
    fn ahead_us(&mut self) -> u64 { self.ahead_us() }
}

fn mixer(rx: Receiver<Msg>) {
    if !favour_this_thread() {
        eprintln!("ui-sound: couldn't raise the mixer thread's priority");
    }
    // The RG556 keeps the card's 1024 (pipewire.conf.d) on the shelf too (`fixed_quantum`), even if an env override is set.
    let env_quantum = std::env::var("POCKETUI_SOUND_QUANTUM").ok().and_then(|v| v.parse().ok());
    let fixed = fixed_quantum();
    let configured_quantum = configured_shelf_quantum(fixed, env_quantum);
    let quantum = quantum_worker();
    // No PipeWire here (`native_alsa_host`): nothing to watch, so no `pw-metadata` is tried every 2 s.
    #[cfg(all(target_os = "linux", feature = "brick"))]
    let watch = !crate::audio_route::native_alsa_host();
    #[cfg(not(all(target_os = "linux", feature = "brick")))]
    let watch = true;
    if watch {
        watch_quantum(quantum.clone());
    }
    CLOSE_SLOT.with(|s| s.set(Some(&CLOSE_FIRST)));
    mixer_with(rx, crate::audio::open_sink, check_audible, quantum, configured_quantum, MuteCheck { fresh: MUTE_FRESH, while_warm: mute_check_while_warm }, || SHELF_REQUESTED.load(Ordering::SeqCst));
}

/// One line in logcat on Android (nothing elsewhere): why the mixer opened or closed the output.
fn note(what: &str) {
    #[cfg(target_os = "android")]
    crate::platform::audio_backend::log_line(4, &format!("ui-sound: {what}"));
    #[cfg(not(target_os = "android"))]
    let _ = what;
}

/// How often an open stream on a route-file host (`audio_route::route_file_host`) or PaperPlane checks whether
/// the destination changed while idle. Route changes are also checked immediately before every `Play`.
const ROUTE_CHECK: Duration = Duration::from_millis(200);

/// Current destination on hosts without PipeWire (TrimUI Brick, BaseOS and PaperPlane). BaseOS and PaperPlane
/// (`audio_target`) return the full target key (`bt:<mac>`, `bt:loopback`, `hdmi`, `usb:<card>:<dev>`, `codec`);
/// TrimUI Brick returns `Some(mac)` or `None`; returns `None` on PipeWire or Android hosts that move live streams
/// themselves.
fn live_route() -> Option<Option<String>> {
    #[cfg(all(target_os = "linux", feature = "brick"))]
    if let Some(target) = crate::audio_target::active_target() {
        crate::audio_target::follow_headphone_buttons(&target);
        return Some(Some(target.route_key()));
    }
    #[cfg(all(target_os = "linux", feature = "brick"))]
    if crate::audio_route::route_file_host() {
        return Some(crate::audio_route::brick_route());
    }
    None
}

/// Bounded retry policy when a busy or missing output forced a temporary fallback open on `codec`.
const ROUTE_FALLBACK_MAX_RETRIES: u32 = 8;
const ROUTE_FALLBACK_RETRY_WAIT: Duration = Duration::from_millis(500);

#[cfg(all(target_os = "linux", feature = "brick"))]
fn parse_route_key(route: &Option<Option<String>>) -> Option<crate::audio_target::AudioTarget> {
    crate::audio_target::AudioTarget::from_route_key(route.as_ref()?.as_deref()?)
}

#[cfg(all(target_os = "linux", feature = "brick"))]
fn notify_route_change(prev: &Option<Option<String>>, next: &Option<Option<String>>) {
    if !crate::audio_target::tracked_host() {
        return;
    }
    crate::audio_route::invalidate_digital_route_gain_cache();
    if [prev, next].into_iter().any(|r| parse_route_key(r).is_some_and(|t| t.needs_volume_sync())) {
        crate::audio_target::sync_volume_async();
    }
}

fn mixer_with<O: MixerOutput>(
    rx: Receiver<Msg>,
    open: impl Fn(crate::audio::Ring) -> Option<O>,
    check_audible: impl Fn() -> Receiver<bool>,
    quantum: SyncSender<Q>,
    configured_quantum: Option<u32>,
    mute_check: impl Into<MuteCheck>,
    start_on_shelf: impl Fn() -> bool,
) {
    mixer_with_route(rx, open, check_audible, quantum, configured_quantum, mute_check, start_on_shelf, live_route);
}

fn mixer_with_route<O: MixerOutput>(
    rx: Receiver<Msg>,
    open: impl Fn(crate::audio::Ring) -> Option<O>,
    check_audible: impl Fn() -> Receiver<bool>,
    quantum: SyncSender<Q>,
    configured_quantum: Option<u32>,
    mute_check: impl Into<MuteCheck>,
    start_on_shelf: impl Fn() -> bool,
    current_route: impl Fn() -> Option<Option<String>>,
) {
    mixer_with_route_policy(
        rx,
        open,
        check_audible,
        quantum,
        configured_quantum,
        mute_check,
        start_on_shelf,
        current_route,
        ROUTE_FALLBACK_RETRY_WAIT,
    );
}

fn mixer_with_route_policy<O: MixerOutput>(
    rx: Receiver<Msg>,
    open: impl Fn(crate::audio::Ring) -> Option<O>,
    check_audible: impl Fn() -> Receiver<bool>,
    quantum: SyncSender<Q>,
    configured_quantum: Option<u32>,
    mute_check: impl Into<MuteCheck>,
    start_on_shelf: impl Fn() -> bool,
    current_route: impl Fn() -> Option<Option<String>>,
    fallback_retry_wait: Duration,
) {
    mixer_with_route_hooks(
        rx,
        open,
        check_audible,
        quantum,
        configured_quantum,
        mute_check,
        start_on_shelf,
        current_route,
        fallback_retry_wait,
        |_prev, _next| {
            #[cfg(all(target_os = "linux", feature = "brick"))]
            notify_route_change(_prev, _next);
        },
        mixer_settled,
    );
}

/// Whether a sound may start: on BaseOS not before the mixers fit where it goes (`baseos::settle_volume`, which starts
/// their helper if they don't). A USB card's samples are zeros until then, so a click played earlier would be lost.
fn mixer_settled() -> bool {
    #[cfg(all(target_os = "linux", feature = "brick"))]
    if crate::baseos::host() {
        let settled = crate::baseos::settle_volume();
        if settled {
            // The zeros from before are cached for a few ms: they would cut the start off the sound let go now.
            crate::audio_route::invalidate_digital_route_gain_cache();
        }
        return settled;
    }
    true
}

/// Whether `route` (`live_route`, `MixerOutput::opened_route`) is the sound chip itself: the codec of BaseOS and PaperPlane, or the Brick
/// without a Bluetooth headset. Never where PipeWire plays, which has no such route.
fn on_the_chip(route: &Option<Option<String>>) -> bool {
    match route {
        Some(None) => true,
        Some(Some(key)) => key == "codec",
        None => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn close_and_drain<O: MixerOutput>(
    restore: bool,
    mut acks: Vec<SyncSender<()>>,
    mut game_ended: bool,
    rx: &Receiver<Msg>,
    warm: &mut bool,
    closing: &mut Option<bool>,
    mute: &mut Option<(Instant, bool)>,
    checking: &mut Option<Receiver<bool>>,
    voices: &mut Vec<Voice>,
    waiting: &mut Vec<(Instant, Voice)>,
    held: &mut Vec<Msg>,
    out: &mut Option<O>,
    opened_route: &mut Option<Option<String>>,
    on_shelf: &mut bool,
    configured_quantum: Option<u32>,
    ask: &impl Fn(Q) -> bool,
    note_msg: Option<&str>,
) {
    *warm = false;
    *closing = None;
    // Whatever was heard before the sleep is old after it (the volume or the output may have changed
    // meanwhile): the first sound or warm-up after the wake asks again before opening anything.
    *mute = None;
    *checking = None;
    // The H700 worker's read stands in for an unanswered check (`audible_or_last_read`): one from
    // before the sleep may be of another sink or level, so it is forgotten too.
    forget_fallback();
    voices.clear();
    waiting.clear();
    held.clear();
    *out = None;
    *opened_route = None;
    while let Ok(m) = rx.try_recv() {
        match m {
            Msg::CloseForSleep(ack) => acks.push(ack),
            Msg::GameEnded => game_ended = true,
            _ => {}
        }
    }
    if *on_shelf {
        ask(Q::Leave(restore));
        *on_shelf = false;
    }
    if game_ended {
        let frames = shelf_quantum(false, configured_quantum);
        ask(Q::GameEnded(frames));
        *on_shelf = frames.is_some();
    }
    if let Some(msg) = note_msg {
        note(msg);
    }
    for ack in acks {
        let _ = ack.try_send(());
    }
}

fn mixer_with_route_hooks<O: MixerOutput>(
    rx: Receiver<Msg>,
    open: impl Fn(crate::audio::Ring) -> Option<O>,
    check_audible: impl Fn() -> Receiver<bool>,
    quantum: SyncSender<Q>,
    configured_quantum: Option<u32>,
    mute_check: impl Into<MuteCheck>,
    start_on_shelf: impl Fn() -> bool,
    current_route: impl Fn() -> Option<Option<String>>,
    fallback_retry_wait: Duration,
    on_route_change: impl Fn(&Option<Option<String>>, &Option<Option<String>>),
    mixer_settled: impl Fn() -> bool,
) {
    let mute_check = mute_check.into();
    let mute_fresh = mute_check.fresh;
    // The sample files, then the Retro style's blips (synthesised here, once, on this thread).
    let bank: Vec<Vec<i16>> = ALL.iter().map(|s| synth(*s)).chain(RETRO_SOUNDS.iter().map(|s| blip(*s).unwrap_or_default())).collect();
    let debug = std::env::var_os("POCKETUI_SOUND_DEBUG").is_some();
    // Asks the quantum thread for a change. New sounds wait from this moment (`CHANGING`), not from when the thread
    // takes it up: a sound let in meanwhile played through the change, or was lost when the output reopened for it.
    // The thread clears it when it is done, also when there was nothing to change.
    let ask = |q: Q| {
        CHANGING.store(true, Ordering::Relaxed);
        let sent = quantum.try_send(q).is_ok();
        if !sent {
            CHANGING.store(false, Ordering::Relaxed);
        }
        sent
    };
    let ring_now = || ui_ring(ON_BLUETOOTH.load(Ordering::Relaxed), FORCED_QUANTUM.load(Ordering::Relaxed), RAISING.load(Ordering::Relaxed));
    let mut out: Option<O> = None;
    let mut opened_route: Option<Option<String>> = None;
    let mut last_seen_route: Option<Option<String>> = current_route();
    let mut fallback_retries: u32 = 0;
    let mut fallback_retry_at: Option<Instant> = None;
    let mut route_checked = Instant::now();
    // Sounds held back while the quantum changes (`CHANGING`) or a new USB card's mixer is set up (`mixer_settled`), each
    // with the moment its wait began, the oldest first.
    let mut waiting: Vec<(Instant, Voice)> = Vec::new();
    // The quantum thread knows pocket-ui is on the shelf (`Q::Shelf`) since the last game or app. Check live after
    // decoding the sound bank so a game launch calling `stop_for()` before or during decoding never gets overwritten.
    let mut on_shelf = start_on_shelf() && shelf_quantum(false, configured_quantum).is_some_and(|f| ask(Q::Shelf(f)));
    let mut voices: Vec<Voice> = Vec::new();
    let mut chunk = vec![0i16; CHUNK_FRAMES * 2];
    let mut last_sound = Instant::now();
    // The last answer of the mute check, and one still on its way.
    let mut mute: Option<(Instant, bool)> = None;
    let mut checking: Option<Receiver<bool>> = None;
    let mut open_failed: Option<Instant> = None;
    // Sounds asked while the sink was last known muted: they wait for a fresh answer instead of opening an output
    // that would be closed again at once (a muted handheld opened and closed a stream for every key press).
    let mut held: Vec<Msg> = Vec::new();
    let mut held_since: Option<Instant> = None;
    // The first sound that found the output closed: when it was asked, and what the opening took (logged once its first chunk is written).
    let mut cold: Option<(Instant, Sound, u128)> = None;
    // A game is starting: close once the voices have ended, giving the quantum back or not (`close_when_done`).
    let mut closing: Option<bool> = None;
    // Closes the output; the shelf's quantum stays (`Q::Shelf`).
    let close = |out: &mut Option<O>, opened_route: &mut Option<Option<String>>| {
        *out = None;
        *opened_route = None;
    };
    // The output is kept open (`keep_warm`): no closing after `KEEP_OPEN`.
    let mut warm = false;
    // A warm stream that ended up on the chip closed all the same (`on_the_chip`): only a sound or another route opens
    // the output again.
    let mut resting = false;
    let slot = CLOSE_SLOT.with(|s| s.get());
    'mixer: loop {
        // A close that couldn't be queued or must cut ahead of queued sounds (`CloseFirst`).
        if let Some((restore, acks)) = slot.and_then(CloseFirst::take) {
            close_and_drain(
                restore,
                acks,
                false,
                &rx,
                &mut warm,
                &mut closing,
                &mut mute,
                &mut checking,
                &mut voices,
                &mut waiting,
                &mut held,
                &mut out,
                &mut opened_route,
                &mut on_shelf,
                configured_quantum,
                &ask,
                Some("closed ahead of a full queue"),
            );
            continue 'mixer;
        }
        // A warm stream outlives any individual sound. Recheck mute while it is open too, so muting an idle shelf
        // releases the stream and lets the sink suspend. A closed warm stream keeps checking for an unmute.
        // Where asking starts programs (`MuteCheck::while_warm`), only the first answer is asked for ahead of a sound.
        if warm && checking.is_none() && !matches!(mute, Some((at, _)) if at.elapsed() < mute_fresh) && (mute.is_none() || (mute_check.while_warm)()) {
            checking = Some(check_audible());
        }
        // The answer the held sounds wait for: audible, they play now (as if asked just now, their wait counted from the
        // ask); muted, they are dropped, as a sound at a muted sink is.
        let mut replay: Vec<Msg> = Vec::new();
        if !held.is_empty() && { take_answer(&mut checking, &mut mute); checking.is_none() } {
            let since = held_since.take();
            if mute.is_some_and(|(_, m)| m) {
                held.clear();
            } else {
                // The one cost of not opening for a muted sink: the first sound after it is unmuted waits for this answer.
                if let Some(since) = since {
                    note(&format!("unmuted: {} sound(s) waited {} ms for the mute answer", held.len(), since.elapsed().as_millis()));
                }
                replay = std::mem::take(&mut held);
            }
        }
        // Closed: sleep until there is something to play. Open: take what came in since the last chunk.
        let first = if out.is_none() && replay.is_empty() {
            if warm && !resting && closing.is_none() && heard_audible(mute) && !open_failed.is_some_and(|t| t.elapsed() < RETRY_OPEN) {
                match rx.try_recv() {
                    Ok(m) => Some(m),
                    Err(std::sync::mpsc::TryRecvError::Empty) => Some(Msg::Warm(true)),
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
                }
            } else {
                match closed_message(&rx, warm, checking.is_some(), !held.is_empty(), if resting { ROUTE_CHECK } else { mute_fresh }) {
                    Ok(m) => Some(m),
                    Err(_) => return,
                }
            }
        } else {
            None
        };
        // Check the priority slot again right after waking so queued plays never run ahead of a sleep/launch close.
        if let Some((restore, mut acks)) = slot.and_then(CloseFirst::take) {
            let first_game_ended = matches!(first, Some(Msg::GameEnded));
            if let Some(Msg::CloseForSleep(ack)) = first {
                acks.push(ack);
            }
            close_and_drain(
                restore,
                acks,
                first_game_ended,
                &rx,
                &mut warm,
                &mut closing,
                &mut mute,
                &mut checking,
                &mut voices,
                &mut waiting,
                &mut held,
                &mut out,
                &mut opened_route,
                &mut on_shelf,
                configured_quantum,
                &ask,
                Some("closed ahead of queued messages"),
            );
            continue 'mixer;
        }
        let mut recheck = false;
        for msg in first.into_iter().chain(replay).chain(std::iter::from_fn(|| rx.try_recv().ok())) {
            let (sound, gain, in_game, asked, after) = match msg {
                Msg::Poll => continue,
                Msg::Recheck => {
                    mute = None;
                    checking = None;
                    recheck = true;
                    continue;
                }
                Msg::CloseForSleep(ack) => {
                    let mut acks = vec![ack];
                    if let Some((_, extra)) = slot.and_then(CloseFirst::take) {
                        acks.extend(extra);
                    }
                    close_and_drain(
                        true,
                        acks,
                        false,
                        &rx,
                        &mut warm,
                        &mut closing,
                        &mut mute,
                        &mut checking,
                        &mut voices,
                        &mut waiting,
                        &mut held,
                        &mut out,
                        &mut opened_route,
                        &mut on_shelf,
                        configured_quantum,
                        &ask,
                        None,
                    );
                    continue 'mixer;
                }
                Msg::Stop(restore) => {
                    voices.clear();
                    waiting.clear();
                    held.clear();
                    // Kept warm and open: closed (and the quantum left) once the launch's own sounds, queued right
                    // after this, have played, as `close_when_done` does; closing now and opening again for them cost
                    // 100 to 300 ms on an H700 while the game starts.
                    if std::mem::take(&mut warm) && out.is_some() {
                        closing = Some(restore);
                        continue;
                    }
                    closing = None;
                    close(&mut out, &mut opened_route);
                    // A game or an app starts: ROCKNIX's quantum for it, or pocket-core's (the same as the shelf's).
                    ask(Q::Leave(restore));
                    on_shelf = false;
                    continue;
                }
                Msg::ForgetWaiting => {
                    waiting.clear();
                    held.clear();
                    forget_unstarted(&mut voices);
                    continue;
                }
                Msg::GameEnded => {
                    let frames = shelf_quantum(false, configured_quantum);
                    ask(Q::GameEnded(frames));
                    on_shelf = frames.is_some();
                    continue;
                }
                Msg::CloseWhenDone(restore) => {
                    warm = false;
                    held.clear();
                    closing = Some(restore);
                    continue;
                }
                Msg::Warm(w) => {
                    warm = w;
                    take_answer(&mut checking, &mut mute);
                    // Resting: the route is still followed, so the speaker is back before the next sound when a USB
                    // card that was busy is unplugged.
                    if w && resting {
                        let route_now = current_route();
                        if route_now == last_seen_route {
                            continue;
                        }
                        if on_the_chip(&route_now) {
                            on_route_change(&last_seen_route, &route_now);
                            last_seen_route = route_now;
                            continue;
                        }
                    }
                    resting = false;
                    // Opened ahead of a sound only for a sink last heard audible. Never for one not heard yet (the
                    // first warm-up after the start) or last heard muted or at 0: an opened stream wakes the sink, and
                    // a speaker amplifier with it, whose hiss and open/close pops are heard even at zero volume. The
                    // closed warm stream asks at the top of the loop, and opens once the answer says audible
                    // (`closed_message` brings this message back).
                    if w && out.is_none() && closing.is_none() && !heard_audible(mute) {
                        continue;
                    }
                    if w && out.is_none() && closing.is_none() && !open_failed.is_some_and(|t| t.elapsed() < RETRY_OPEN) {
                        // Opened ahead of the first sound, with the mute check beside it if the last answer is stale.
                        if checking.is_none() && !matches!(mute, Some((at, _)) if at.elapsed() < mute_fresh) {
                            checking = Some(check_audible());
                        }
                        let t = Instant::now();
                        note("open: kept warm");
                        let route_now = current_route();
                        if route_now.is_some() && route_now != last_seen_route {
                            on_route_change(&last_seen_route, &route_now);
                            last_seen_route = route_now.clone();
                            fallback_retries = 0;
                            fallback_retry_at = None;
                        }
                        out = open(ring_now());
                        match &out {
                            Some(s) => {
                                let actual = s.opened_route().or_else(|| route_now.clone());
                                if actual != route_now {
                                    fallback_retries = fallback_retries.saturating_add(1);
                                    fallback_retry_at = Some(Instant::now() + fallback_retry_wait);
                                } else {
                                    fallback_retries = 0;
                                    fallback_retry_at = None;
                                }
                                opened_route = actual;
                                #[cfg(all(target_os = "linux", feature = "brick"))]
                                crate::audio_route::invalidate_digital_route_gain_cache();
                                route_checked = Instant::now();
                                if debug {
                                    println!("ui-sound: kept warm, opened {} in {} ms", s.name(), t.elapsed().as_millis());
                                }
                            }
                            None => open_failed = Some(Instant::now()),
                        }
                        if out.is_some() && !on_shelf {
                            if let Some(frames) = shelf_quantum(false, configured_quantum) {
                                on_shelf = ask(Q::Shelf(frames));
                            }
                        }
                        last_sound = Instant::now();
                    }
                    continue;
                }
                Msg::Play(sound, gain, in_game, asked, after) => (sound, gain, in_game, asked, after),
            };
            let picked = asked.elapsed();
            // On route-file hosts (Brick, BaseOS) and PaperPlane there is no PipeWire to move an open ALSA stream when a Bluetooth
            // headset or USB-C DAC connects or disconnects, or when a previously busy USB DAC becomes free after a
            // codec fallback: drop the stale stream first so this sound opens the desired route (bounded on fallback).
            if out.is_some() {
                let route_now = current_route();
                if route_now.is_some() {
                    // Process desired-route changes BEFORE comparing against `opened_route` so unplugging a
                    // previously busy USB DAC while `codec` is already open still updates `last_seen_route`,
                    // resets fallback retries, and restores the speaker mixer.
                    let desired_changed = route_now != last_seen_route;
                    if desired_changed {
                        on_route_change(&last_seen_route, &route_now);
                        last_seen_route = route_now.clone();
                        fallback_retries = 0;
                        fallback_retry_at = None;
                    }
                    if route_now != opened_route {
                        let should_reopen = desired_changed
                            || (fallback_retries < ROUTE_FALLBACK_MAX_RETRIES
                                && fallback_retry_at.is_none_or(|t| Instant::now() >= t));
                        if should_reopen {
                            note("close: audio route changed");
                            voices.clear();
                            close(&mut out, &mut opened_route);
                            open_failed = None;
                        }
                    }
                }
            }
            let was_open = out.is_some();
            resting = false;
            let mut open_ms = 0;
            take_answer(&mut checking, &mut mute);
            if out.is_none() {
                // Muted or at 0? Asked fresh, but beside the opening: a stale value can be wrong both ways (sounds
                // after a mute, or none for a while after Vol+ brought the volume back), and waiting for pactl
                // (two processes) before the first sound cost more than the stream does. A sound that starts and
                // finds the sink muted plays into a muted sink: silence.
                let muted_before = matches!(mute, Some((at, true)) if at.elapsed() < mute_fresh);
                if muted_before || open_failed.is_some_and(|t| t.elapsed() < RETRY_OPEN) {
                    continue;
                }
                // Last known muted, the answer old, or no answer yet: ask and open only if it is audible now. Opening
                // beside the check (below) is for a sink last heard audible, where the stream is wanted nearly every
                // time; a sink at 0 would only be woken by it (an H700's amplifier with it: ticks at zero volume).
                if !heard_audible(mute) {
                    if checking.is_none() {
                        checking = Some(check_audible());
                    }
                    held.push(Msg::Play(sound, gain, in_game, asked, after));
                    held_since.get_or_insert_with(Instant::now);
                    continue;
                }
                if !matches!(mute, Some((at, _)) if at.elapsed() < mute_fresh) && checking.is_none() {
                    checking = Some(check_audible());
                }
                let t = Instant::now();
                note(&format!("open: for {sound:?}"));
                let route_now = current_route();
                if route_now.is_some() && route_now != last_seen_route {
                    on_route_change(&last_seen_route, &route_now);
                    last_seen_route = route_now.clone();
                    fallback_retries = 0;
                    fallback_retry_at = None;
                }
                out = open(ring_now());
                open_ms = t.elapsed().as_millis();
                match &out {
                    Some(s) => {
                        let actual = s.opened_route().or_else(|| route_now.clone());
                        if actual != route_now {
                            fallback_retries = fallback_retries.saturating_add(1);
                            fallback_retry_at = Some(Instant::now() + fallback_retry_wait);
                        } else {
                            fallback_retries = 0;
                            fallback_retry_at = None;
                        }
                        opened_route = actual;
                        #[cfg(all(target_os = "linux", feature = "brick"))]
                        crate::audio_route::invalidate_digital_route_gain_cache();
                        route_checked = Instant::now();
                        if debug {
                            println!("ui-sound: opened {} in {} ms", s.name(), open_ms);
                        }
                    }
                    None => {
                        eprintln!("ui-sound: no audio output");
                        open_failed = Some(Instant::now());
                        continue;
                    }
                }
            }
            if !was_open && after.is_zero() {
                cold = Some((asked, sound, open_ms));
            }
            // On the shelf (also with the output still open from a game's pause menu): its own quantum, once; the
            // quantum thread keeps it from then on.
            if !on_shelf {
                if let Some(frames) = shelf_quantum(in_game, configured_quantum) {
                    on_shelf = ask(Q::Shelf(frames));
                }
            }
            // The wait counts from when it was asked: the time it took to get here (opening the output) is part of it.
            let wait = (rate() as u128 * after.saturating_sub(asked.elapsed()).as_micros() / 1_000_000) as usize;
            let voice = Voice {
                // One atomic load: Retro on swaps the menu sounds for blips.
                sound: bank_index(sound, crate::retro::on()),
                pos: 0,
                gain,
                wait,
                #[cfg(target_os = "android")]
                due: asked + after,
            };
            // The quantum is changing (right after a game), or the USB card's mixer isn't set up yet: the sound waits for
            // it rather than play through it.
            let changing = CHANGING.load(Ordering::Relaxed);
            if changing || !mixer_settled() {
                // Presses while a mixer is set up don't pile up into one loud click: the last one counts, for its own time.
                if !changing {
                    waiting.retain(|(_, v)| v.sound != voice.sound || v.wait != voice.wait);
                }
                waiting.push((Instant::now(), voice));
            } else {
                if voices.len() >= MAX_VOICES {
                    voices.remove(0);
                }
                voices.push(voice);
            }
            last_sound = Instant::now();
            if debug {
                if let Some(o) = out.as_mut() {
                    println!(
                        "ui-sound: {sound:?} at gain {gain:.3}: thread took it after {} us ({}), open {open_ms} ms, {} us already queued",
                        picked.as_micros(),
                        if was_open { "output open" } else { "output closed" },
                        o.latency_us()
                    );
                }
            }
        }
        if recheck && checking.is_none() {
            checking = Some(check_audible());
        }
        // The mute check came back: muted, so the output closes again and gives PipeWire's quantum back.
        take_answer(&mut checking, &mut mute);
        if mute.is_some_and(|(_, m)| m) {
            if out.is_some() {
                note("close: muted");
                voices.clear();
                waiting.clear();
                close(&mut out, &mut opened_route);
            }
            if on_shelf && closing.is_none() {
                ask(Q::Leave(true));
                on_shelf = false;
            }
        }
        VOICES.store(!voices.is_empty(), Ordering::Relaxed);
        // Sounds that waited for a quantum change go on when it is done, or after `CHANGE_WAIT` whatever happens. For a
        // mixer there is no such way out: until it is set up the card gets zeros, and a sound let go into them would come
        // out without its start. What has waited longer than `SETTLE_WAIT` is dropped; the next press is asked for anew.
        waiting.retain(|(since, _)| since.elapsed() <= SETTLE_WAIT);
        if waiting.first().is_some_and(|(since, _)| !CHANGING.load(Ordering::Relaxed) || since.elapsed() > CHANGE_WAIT)
            && mixer_settled()
        {
            for (_, v) in waiting.drain(..) {
                if voices.len() >= MAX_VOICES {
                    voices.remove(0);
                }
                voices.push(v);
            }
        }
        // An idle warm stream on a route-file host follows headset/USB-DAC connects/disconnects promptly
        // and performs bounded retries when a previously busy USB DAC fell back to `codec`.
        if out.is_some() && (recheck || route_checked.elapsed() >= ROUTE_CHECK) {
            route_checked = Instant::now();
            // A stream opened ahead of a sound gets its USB card's mixer set up now, not with the first click.
            mixer_settled();
            let route_now = current_route();
            if route_now.is_some() {
                // Process desired-route changes BEFORE checking `route_now != opened_route`: if a busy USB
                // DAC fell back onto an open `codec` stream (with speaker muted by `volume`) and USB is later
                // unplugged without any key press, `route_now == opened_route == codec` must still trigger
                // mixer restore, update `last_seen_route`, and reset `fallback_retries`.
                let desired_changed = route_now != last_seen_route;
                if desired_changed {
                    on_route_change(&last_seen_route, &route_now);
                    last_seen_route = route_now.clone();
                    fallback_retries = 0;
                    fallback_retry_at = None;
                }
                if route_now != opened_route {
                    let should_reopen = desired_changed
                        || (fallback_retries < ROUTE_FALLBACK_MAX_RETRIES
                            && fallback_retry_at.is_none_or(|t| Instant::now() >= t));
                    if should_reopen {
                        note("close: audio route changed");
                        voices.clear();
                        close(&mut out, &mut opened_route);
                        open_failed = None;
                        // Back on the chip (headphones gone) after a while without a sound: it rests already.
                        resting = warm && on_the_chip(&route_now) && last_sound.elapsed() > KEEP_OPEN;
                        if warm && !resting && closing.is_none() && heard_audible(mute) {
                            let t = Instant::now();
                            note("open: route changed");
                            out = open(ring_now());
                            match &out {
                                Some(s) => {
                                    let actual = s.opened_route().or_else(|| route_now.clone());
                                    if actual != route_now {
                                        fallback_retries = fallback_retries.saturating_add(1);
                                        fallback_retry_at = Some(Instant::now() + fallback_retry_wait);
                                    } else {
                                        fallback_retries = 0;
                                        fallback_retry_at = None;
                                    }
                                    opened_route = actual;
                                    #[cfg(all(target_os = "linux", feature = "brick"))]
                                    crate::audio_route::invalidate_digital_route_gain_cache();
                                    if debug {
                                        println!("ui-sound: reopened {} on new route in {} ms", s.name(), t.elapsed().as_millis());
                                    }
                                }
                                None => open_failed = Some(Instant::now()),
                            }
                        }
                    }
                }
            }
        }
        // The graph's quantum changed (or the output moved to or from Bluetooth) while open: a stream with the buffer
        // for it. To the longer one at once (the short one plays broken there), back to the short one between sounds.
        let want = ring_now();
        if out
            .as_ref()
            .and_then(|o| o.ring())
            .is_some_and(|r| r != want && (want == crate::audio::Ring::Cycle || voices.is_empty()))
        {
            note("open: ring changed");
            let route_now = current_route();
            if route_now.is_some() && route_now != last_seen_route {
                on_route_change(&last_seen_route, &route_now);
                last_seen_route = route_now.clone();
                fallback_retries = 0;
                fallback_retry_at = None;
            }
            if route_now.is_some() {
                close(&mut out, &mut opened_route);
            }
            if let Some(new) = open(want) {
                let actual = new.opened_route().or_else(|| route_now.clone());
                if actual != route_now {
                    fallback_retries = fallback_retries.saturating_add(1);
                    fallback_retry_at = Some(Instant::now() + fallback_retry_wait);
                } else {
                    fallback_retries = 0;
                    fallback_retry_at = None;
                }
                out = Some(new);
                opened_route = actual;
                #[cfg(all(target_os = "linux", feature = "brick"))]
                crate::audio_route::invalidate_digital_route_gain_cache();
                route_checked = Instant::now();
            }
        }
        let Some(o) = out.as_mut() else {
            // What waited for its moment on the stream that is gone would come out of place on the next one.
            waiting.clear();
            // Nothing open (muted, no output): nothing to close later, but the game's quantum all the same.
            if let Some(restore) = closing.take() {
                ask(Q::Leave(restore));
                on_shelf = false;
            }
            continue;
        };
        #[cfg(target_os = "android")]
        keep_their_moment(&mut voices, o);
        #[cfg(all(target_os = "linux", feature = "brick"))]
        {
            let target = parse_route_key(&opened_route);
            let gain = crate::audio::output_gain_for(target.as_ref());
            mix_with_gain(&mut chunk, &mut voices, &bank, gain);
        }
        #[cfg(not(all(target_os = "linux", feature = "brick")))]
        mix(&mut chunk, &mut voices, &bank);
        // Blocks until the output has room: this thread runs at the sound card's pace while open.
        if !o.write(&chunk) {
            note("close: write failed");
            voices.clear();
            if !warm {
                waiting.clear();
            }
            close(&mut out, &mut opened_route);
            continue;
        }
        if let Some((asked, sound, open_ms)) = cold.take() {
            note(&format!("{sound:?} asked, first chunk written after {} ms (opening {open_ms} ms)", asked.elapsed().as_millis()));
        }
        if let Some(restore) = closing.filter(|_| voices.is_empty() && waiting.is_empty()) {
            closing = None;
            close(&mut out, &mut opened_route);
            ask(Q::Leave(restore));
            on_shelf = false;
            continue;
        }
        // On the chip a warm stream closes too: a USB card was busy and the backend fell back to the codec, or headphones
        // went. The event loop's lease (`warm_until`) goes by the wanted route, and sleeps until it is over.
        if voices.is_empty() && waiting.is_empty() && last_sound.elapsed() > KEEP_OPEN && (!warm || on_the_chip(&opened_route)) {
            note("close: quiet");
            resting = warm;
            close(&mut out, &mut opened_route);
            // The answer stays, stale: the next sound opens beside a fresh check, as for a sink last heard audible.
        }
    }
}

/// Closed outputs sleep indefinitely outside the shelf. A warm one wakes to finish a mute query, notice an unmute
/// or retry after a stream failure; `keep_warm` sends only transitions, so waiting for another UI event loses warmth.
fn closed_message(rx: &Receiver<Msg>, warm: bool, checking: bool, held: bool, retry: Duration) -> Result<Msg, std::sync::mpsc::RecvError> {
    if !warm && !(held && checking) {
        return rx.recv();
    }
    match rx.recv_timeout(if held && checking { HELD_POLL } else if checking { MUTE_PENDING.min(retry) } else { retry }) {
        Ok(msg) => Ok(msg),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Ok(if warm { Msg::Warm(true) } else { Msg::Poll }),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err(std::sync::mpsc::RecvError),
    }
}

/// The sink was last heard audible (an old answer counts too: the opening checks again beside it). Not before any
/// answer, and not when it was last heard muted or at 0.
fn heard_audible(mute: Option<(Instant, bool)>) -> bool {
    matches!(mute, Some((_, false)))
}

/// Takes the mute check's answer if it has come, into `mute`. True when it did.
fn take_answer(checking: &mut Option<Receiver<bool>>, mute: &mut Option<(Instant, bool)>) -> bool {
    let Some(rx) = checking.as_ref() else { return false };
    match rx.try_recv() {
        Ok(audible) => {
            *mute = Some((Instant::now(), !audible));
            *checking = None;
            true
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => false,
        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
            // The check could not run: unknown counts as audible, as `audible` takes a missing pactl. Sounds waiting
            // for this answer play instead of asking again forever.
            if mute.is_none() {
                *mute = Some((Instant::now(), false));
            }
            *checking = None;
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    /// H700-MENU-FEEL (15.11.2026): the click after a pause came 100 ms to 1 s late on the RG35XX Plus, because the warm
    /// output closed 2 s after the last press and its sink suspended 5 s later. A pause to read a page keeps it warm now.
    #[test]
    fn a_pause_between_presses_keeps_the_sound_output_warm() {
        for pause in [2, 5, 6, 10, 30] {
            assert!(warm_lease_holds(Duration::from_secs(pause)), "{pause} s after a press the next click would reopen the output");
        }
        // Longer than the speaker sink's suspend after quiet (5 s on ROCKNIX), or the next press pays its wake.
        assert!(WARM_LEASE > Duration::from_secs(5) * 6, "{WARM_LEASE:?}");
        // A menu left alone still releases the silent stream (docs/IDLE.md), well before the screen goes dark by itself.
        assert!(!warm_lease_holds(WARM_LEASE));
        assert!(!warm_lease_holds(Duration::from_secs(120)));
    }

    fn at(at: u64) -> View {
        View { overlay: Overlay::None, at }
    }

    fn over(overlay: Overlay, at: u64) -> View {
        View { overlay, at }
    }

    #[test]
    fn the_shelf_lowers_pipewires_quantum_while_the_output_is_open_a_game_does_not() {
        // ROCKNIX's 1024 frames put one quantum of silence ahead of every sound; pocket-core's 256 (a game) is kept.
        assert_eq!(shelf_quantum(false, None), Some(SHELF_QUANTUM));
        assert_eq!(shelf_quantum(true, None), None, "pocket-core holds its own in a game");
        assert_eq!(shelf_quantum(false, Some(0)), None, "POCKETUI_SOUND_QUANTUM=0 keeps ROCKNIX's");
        assert_eq!(shelf_quantum(false, Some(512)), Some(512));
    }

    #[test]
    fn the_buffer_follows_the_quantum_the_graph_is_seen_at() {
        use crate::audio::Ring;
        assert_eq!(ui_ring(false, 256, false), Ring::Short, "the shelf's or a pocket-core game's 256 on the speaker");
        assert_eq!(ui_ring(false, 128, false), Ring::Short);
        assert_eq!(ui_ring(false, 1024, false), Ring::Cycle, "ROCKNIX's 1024: a standalone game, the shelf before it lowers");
        assert_eq!(ui_ring(false, 0, false), Ring::Cycle, "nothing forced: the graph picks, so no short buffer");
        assert_eq!(ui_ring(false, u32::MAX, false), Ring::Cycle, "not known (no pw-metadata): the buffer right everywhere");
        assert_eq!(ui_ring(false, 256, true), Ring::Cycle, "about to go up: the longer buffer first");
        assert_eq!(ui_ring(true, 256, false), Ring::Cycle, "headphones");
    }

    #[test]
    fn the_forced_quantum_is_read_from_pw_metadata() {
        assert_eq!(forced_quantum_of("update: id:0 key:'clock.force-quantum' value:'256' type:''"), Some(256));
        assert_eq!(forced_quantum_of("update: id:0 key:'clock.force-quantum' value:'0' type:''"), Some(0));
        assert_eq!(forced_quantum_of("update: id:0 key:'clock.quantum' value:'1024' type:''"), None, "another key");
        assert_eq!(forced_quantum_of("Found \"settings\" metadata 29"), None);
        assert_eq!(forced_quantum_of("update: id:0 key:'clock.force-quantum' value:'' type:''"), None, "removed");
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_the_quantum_monitor_dies_with_its_reader_and_releases_its_lock() {
        use std::os::fd::AsRawFd;
        use std::os::unix::process::{CommandExt, ExitStatusExt};
        let dir = TestDir::new("quantum-monitor-owner");
        let helper = dir.join("metadata");
        crate::testutil::write_executable(&helper, "#!/bin/sh\nexec sleep 30\n");
        let lock_path = dir.join("build.lock");
        let path = std::ffi::CString::new(lock_path.to_str().unwrap()).unwrap();
        let (child_tx, child_rx) = sync_channel(1);
        let (stop_tx, stop_rx) = sync_channel(1);
        let owner = std::thread::spawn(move || {
            let mut cmd = quantum_watch_command(helper.as_os_str());
            // Simulate an inherited build lock only in this child. An inheritable descriptor
            // in the test process could leak through an unrelated test's concurrent fork.
            unsafe {
                cmd.pre_exec(move || {
                    let fd = libc::open(path.as_ptr(), libc::O_CREAT | libc::O_RDWR, 0o600);
                    if fd < 0 || libc::flock(fd, libc::LOCK_EX) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            child_tx.send(cmd.spawn().unwrap()).unwrap();
            stop_rx.recv().unwrap();
        });
        let mut child = child_rx.recv().unwrap();
        let probe = std::fs::File::open(lock_path).unwrap();
        // SAFETY: probe owns a live descriptor; flock only changes its advisory lock.
        let held = unsafe { libc::flock(probe.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0;
        stop_tx.send(()).unwrap();
        owner.join().unwrap();
        let until = Instant::now() + crate::testutil::timeout(Duration::from_secs(5));
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() { break Some(status); }
            if Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(held, "the live monitor must hold the simulated inherited lock");
        assert_eq!(status.and_then(|s| s.signal()), Some(libc::SIGTERM), "the monitor must end with its reader");
        // SAFETY: same descriptor as above; the monitor has exited and must have released its copy.
        assert_eq!(unsafe { libc::flock(probe.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }, 0);
    }

    /// A system for the quantum thread: no Bluetooth, and a log of what was set, with whether the buffer had been
    /// told to go long first.
    #[derive(Clone, Default)]
    struct Graph(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

    static TEST_RAISING: AtomicBool = AtomicBool::new(false);

    impl crate::audio_route::System for Graph {
        fn connections(&self) -> Option<Vec<String>> {
            Some(Vec::new())
        }
        fn default_sink(&self) -> Option<String> {
            None
        }
        fn force(&self, frames: u32) -> bool {
            self.0.lock().unwrap().push(format!("force {frames}"));
            true
        }
        fn restore(&self) {
            let long_first = TEST_RAISING.load(Ordering::Relaxed);
            self.0.lock().unwrap().push(format!("restore{}", if long_first { "" } else { " UNANNOUNCED" }));
        }
    }

    /// 2026-10-28: the restore after a game ran on a thread of its own and could land after the shelf had lowered the
    /// quantum, a raise came with no warning to the short buffer, and the shelf's quantum changed under the first sound
    /// after quiet. Now one thread does all of it in the order asked, every raise is announced, the shelf's quantum is
    /// set again right after a game (before any sound) and holds while on the shelf, and a change by someone else is
    /// set right.
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_the_quantum_changes_in_order_and_every_raise_is_announced() {
        let g = Graph::default();
        static CHANGING_T: AtomicBool = AtomicBool::new(false);
        static SEEN_T: AtomicU32 = AtomicU32::new(u32::MAX);
        static VOICES_T: AtomicBool = AtomicBool::new(false);
        static BLUETOOTH_T: AtomicBool = AtomicBool::new(false);
        static SHELF_T: AtomicBool = AtomicBool::new(true);
        let tx = quantum_worker_flags(
            g.clone(),
            &TEST_RAISING,
            &CHANGING_T,
            &SEEN_T,
            &VOICES_T,
            RouteWatch { bluetooth: &BLUETOOTH_T, shelf_requested: &SHELF_T, every: crate::audio_route::CHECK_EVERY },
        );
        let steps = [
            Q::Shelf(256),
            Q::Shelf(256),
            Q::GameEnded(Some(256)),
            Q::Leave(true),
            Q::Leave(true),
            Q::GameEnded(None),
            Q::Shelf(256),
            Q::Seen(256),
            Q::Seen(1024),
        ];
        for q in steps {
            tx.send(q).unwrap();
        }
        drop(tx);
        let want = ["force 256", "restore", "force 256", "restore", "restore", "force 256", "force 256"];
        let t0 = Instant::now();
        while g.0.lock().unwrap().len() < want.len() && t0.elapsed() < crate::testutil::timeout(Duration::from_secs(3)) {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(
            *g.0.lock().unwrap(),
            want,
            "the shelf once; a game's end: restore, then the shelf's 256 at once; leaving restores once; a game ending \
             off the shelf only restores; 1024 seen on the shelf is set right, 256 seen is left"
        );
        assert!(!TEST_RAISING.load(Ordering::Relaxed), "not left raising");
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_the_idle_shelf_follows_bluetooth_without_a_sound_or_a_quantum_event() {
        use std::sync::{Arc, Mutex};
        static RAISING_T: AtomicBool = AtomicBool::new(false);
        static CHANGING_T: AtomicBool = AtomicBool::new(false);
        static SEEN_T: AtomicU32 = AtomicU32::new(256);
        static VOICES_T: AtomicBool = AtomicBool::new(false);
        static BLUETOOTH_T: AtomicBool = AtomicBool::new(false);
        static SHELF_T: AtomicBool = AtomicBool::new(true);
        #[derive(Clone, Default)]
        struct RouteGraph {
            connected: Arc<AtomicBool>,
            events: Arc<Mutex<Vec<&'static str>>>,
        }
        impl crate::audio_route::System for RouteGraph {
            fn connections(&self) -> Option<Vec<String>> {
                Some(if self.connected.load(Ordering::Relaxed) {
                    vec!["hci0:1".into()]
                } else {
                    Vec::new()
                })
            }
            fn default_sink(&self) -> Option<String> {
                Some("bluez_output.AA_BB.1".into())
            }
            fn force(&self, _: u32) -> bool {
                self.events.lock().unwrap().push("force");
                true
            }
            fn restore(&self) {
                self.events
                    .lock()
                    .unwrap()
                    .push(if RAISING_T.load(Ordering::Relaxed) { "restore" } else { "UNANNOUNCED" });
            }
        }
        let graph = RouteGraph::default();
        let tx = quantum_worker_flags(
            graph.clone(),
            &RAISING_T,
            &CHANGING_T,
            &SEEN_T,
            &VOICES_T,
            RouteWatch { bluetooth: &BLUETOOTH_T, shelf_requested: &SHELF_T, every: Duration::from_millis(20) },
        );
        let wait_for = |events: usize| {
            let start = Instant::now();
            while graph.events.lock().unwrap().len() < events && start.elapsed() < crate::testutil::timeout(Duration::from_secs(2)) {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(graph.events.lock().unwrap().len(), events);
        };
        tx.send(Q::Shelf(256)).unwrap();
        wait_for(1);
        graph.connected.store(true, Ordering::Relaxed);
        wait_for(2);
        assert!(BLUETOOTH_T.load(Ordering::Relaxed), "the mixer must use the long Bluetooth buffer");
        graph.connected.store(false, Ordering::Relaxed);
        wait_for(3);
        assert!(!BLUETOOTH_T.load(Ordering::Relaxed));
        assert_eq!(*graph.events.lock().unwrap(), ["force", "restore", "force"]);
        // The route changes again just as a game starts. stop_for revokes periodic work synchronously, even if
        // the quantum worker has already started its 25 ms raise lead and has not read Leave yet.
        graph.connected.store(true, Ordering::Relaxed);
        let start = Instant::now();
        while !RAISING_T.load(Ordering::Relaxed) && start.elapsed() < crate::testutil::timeout(Duration::from_secs(2)) {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(RAISING_T.load(Ordering::Relaxed));
        SHELF_T.store(false, Ordering::SeqCst);
        tx.send(Q::Leave(false)).unwrap();
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(graph.events.lock().unwrap().len(), 3, "a running game owns route changes now");
    }

    #[test]
    fn a_write_is_short_enough_to_start_a_sound_within_three_milliseconds() {
        assert!(CHUNK_FRAMES as u32 * 1000 / RATE <= 3, "{CHUNK_FRAMES} frames");
    }

    #[test]
    fn the_mute_answer_is_taken_when_it_has_come() {
        let (tx, rx) = sync_channel(1);
        let (mut checking, mut mute) = (Some(rx), None);
        assert!(!take_answer(&mut checking, &mut mute) && checking.is_some() && mute.is_none(), "not yet");
        tx.send(false).unwrap();
        assert!(take_answer(&mut checking, &mut mute));
        assert!(checking.is_none() && mute.is_some_and(|(_, muted)| muted), "not audible = muted");
        assert!(!take_answer(&mut checking, &mut mute), "nothing pending any more");
    }

    #[test]
    fn a_closed_warm_stream_retries_without_another_ui_event() {
        let (tx, rx) = sync_channel(16);
        // Initial mute, a failed open or a failed write: the UI still considers the shelf warm and sends no new
        // Warm(true). The mixer must wake itself to consume the pending answer and open after an unmute/recovery.
        assert!(matches!(closed_message(&rx, true, true, false, MUTE_FRESH), Ok(Msg::Warm(true))));
        tx.send(Msg::Stop(false)).unwrap();
        assert!(matches!(closed_message(&rx, true, true, false, MUTE_FRESH), Ok(Msg::Stop(false))), "a stop wins over the retry timer");
        tx.send(Msg::Warm(false)).unwrap();
        assert!(matches!(closed_message(&rx, false, false, false, MUTE_FRESH), Ok(Msg::Warm(false))));
        drop(tx);
        assert!(closed_message(&rx, true, false, false, MUTE_FRESH).is_err(), "no retry after the sender has gone");
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_the_mixer_releases_muted_warm_streams_and_recovers_without_ui_input() {
        use std::sync::Arc;
        use std::sync::atomic::AtomicUsize;
        #[derive(Default)]
        struct State {
            audible: AtomicBool,
            active: AtomicUsize,
            opens: AtomicUsize,
            fail_write: AtomicBool,
        }
        struct SilentSink(Arc<State>);
        impl MixerOutput for SilentSink {
            fn ring(&self) -> Option<crate::audio::Ring> { None }
            fn name(&self) -> &'static str { "silent test stream" }
            fn latency_us(&mut self) -> u64 { 0 }
            fn write(&mut self, _: &[i16]) -> bool {
                std::thread::sleep(Duration::from_millis(1));
                !self.0.fail_write.swap(false, Ordering::SeqCst)
            }
        }
        impl Drop for SilentSink {
            fn drop(&mut self) {
                self.0.active.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let state = Arc::new(State::default());
        let (tx, rx) = sync_channel(16);
        let (quantum, _quantum_rx) = sync_channel(32);
        let s = state.clone();
        let mixer = std::thread::spawn(move || {
            let checking = s.clone();
            mixer_with(rx, move |_| {
                s.active.fetch_add(1, Ordering::SeqCst);
                s.opens.fetch_add(1, Ordering::SeqCst);
                Some(SilentSink(s.clone()))
            }, move || {
                let (tx, rx) = sync_channel(1);
                tx.send(checking.audible.load(Ordering::SeqCst)).unwrap();
                rx
            }, quantum, Some(0), Duration::from_millis(20), || true);
        });
        let wait_for = |predicate: &dyn Fn() -> bool| {
            let start = Instant::now();
            while !predicate() && start.elapsed() < crate::testutil::timeout(Duration::from_secs(2)) {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(predicate());
        };
        // Start already muted: warm-up asks first and opens nothing while the answer says muted.
        tx.send(Msg::Warm(true)).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(state.opens.load(Ordering::SeqCst), 0, "no stream for a sink not heard audible");
        state.audible.store(true, Ordering::SeqCst);
        wait_for(&|| state.active.load(Ordering::SeqCst) == 1);
        // Now mute an existing warm stream, with no further Warm or Play messages.
        state.audible.store(false, Ordering::SeqCst);
        wait_for(&|| state.active.load(Ordering::SeqCst) == 0);
        state.audible.store(true, Ordering::SeqCst);
        wait_for(&|| state.active.load(Ordering::SeqCst) == 1);
        let opened = state.opens.load(Ordering::SeqCst);
        state.fail_write.store(true, Ordering::SeqCst);
        wait_for(&|| state.opens.load(Ordering::SeqCst) > opened && state.active.load(Ordering::SeqCst) == 1);
        // End while closed: disconnecting the sender must let the mixer finish, rather than retain its test stream.
        state.audible.store(false, Ordering::SeqCst);
        wait_for(&|| state.active.load(Ordering::SeqCst) == 0);
        drop(tx);
        mixer.join().unwrap();
    }

    /// A mixer on a silent in-memory output: how often it was opened, what is open, what was written (and when it first was).
    struct Rig {
        audible: Arc<AtomicBool>,
        opens: Arc<std::sync::atomic::AtomicUsize>,
        active: Arc<std::sync::atomic::AtomicUsize>,
        loud_writes: Arc<std::sync::atomic::AtomicUsize>,
        checks: Arc<std::sync::atomic::AtomicUsize>,
        hold_check: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
        tx: SyncSender<Msg>,
        mixer: Option<std::thread::JoinHandle<()>>,
    }
    use std::sync::Arc;
    impl Rig {
        fn start(audible: bool) -> Rig {
            Self::start_with(audible, None)
        }
        fn start_with(audible: bool, close_slot: Option<&'static CloseFirst>) -> Rig {
            use std::sync::atomic::AtomicUsize;
            struct Silent(Arc<AtomicUsize>, Arc<AtomicUsize>);
            impl MixerOutput for Silent {
                fn ring(&self) -> Option<crate::audio::Ring> { None }
                fn name(&self) -> &'static str { "silent test stream" }
                fn latency_us(&mut self) -> u64 { 0 }
                fn write(&mut self, samples: &[i16]) -> bool {
                    std::thread::sleep(Duration::from_millis(1));
                    if samples.iter().any(|s| *s != 0) { self.1.fetch_add(1, Ordering::SeqCst); }
                    true
                }
            }
            impl Drop for Silent {
                fn drop(&mut self) { self.0.fetch_sub(1, Ordering::SeqCst); }
            }
            let audible = Arc::new(AtomicBool::new(audible));
            let (opens, active, loud, checks) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
            let hold_check = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
            let (tx, rx) = sync_channel(16);
            let (quantum, _quantum_rx) = sync_channel(32);
            let (a, o, l, ask, ch, hc) = (active.clone(), opens.clone(), loud.clone(), audible.clone(), checks.clone(), hold_check.clone());
            let mixer = std::thread::spawn(move || {
                CLOSE_SLOT.with(|s| s.set(close_slot));
                mixer_with(rx, move |_| {
                    a.fetch_add(1, Ordering::SeqCst);
                    o.fetch_add(1, Ordering::SeqCst);
                    Some(Silent(a.clone(), l.clone()))
                }, move || {
                    let (tx, rx) = sync_channel(1);
                    ch.fetch_add(1, Ordering::SeqCst);
                    if *hc.0.lock().unwrap() {
                        let (ask, hc) = (ask.clone(), hc.clone());
                        std::thread::spawn(move || {
                            let mut held = hc.0.lock().unwrap();
                            while *held {
                                held = hc.1.wait(held).unwrap();
                            }
                            let _ = tx.send(ask.load(Ordering::SeqCst));
                        });
                    } else {
                        tx.send(ask.load(Ordering::SeqCst)).unwrap();
                    }
                    rx
                }, quantum, Some(0), Duration::from_millis(20), || true);
            });
            Rig { audible, opens, active, loud_writes: loud, checks, hold_check, tx, mixer: Some(mixer) }
        }
        fn press(&self) {
            self.tx.send(Msg::Play(Sound::Nav, 1.0, false, Instant::now(), Duration::ZERO)).unwrap();
        }
        fn opens(&self) -> usize { self.opens.load(Ordering::SeqCst) }
        /// Streams open right now.
        fn open_now(&self) -> usize { self.active.load(Ordering::SeqCst) }
        fn finish(mut self) {
            let (tx, _) = sync_channel(1);
            drop(std::mem::replace(&mut self.tx, tx));
            self.mixer.take().unwrap().join().unwrap();
        }
    }

    /// A press on a film clicks, and the film opens its sound within a second: less than the click's stream stays open. Where one
    /// stream holds the chip it is closed before the player starts, and nothing opens it again until the film is over.
    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn a_film_right_after_a_click_finds_the_chip_free() {
        let Ok(host) = std::env::var("POCKETUI_TEST_SOUND_HOST") else {
            return crate::testutil::on_sound_hosts("ui_sound::tests::a_film_right_after_a_click_finds_the_chip_free", &[]);
        };
        let rig = Rig::start_with(true, Some(&CLOSE_FIRST));
        assert!(TX.set(rig.tx.clone()).is_ok(), "this process has no other mixer");
        assert_eq!(crate::audio_route::exclusive_pcm_host(), host.starts_with("baseos"), "{host}");
        rig.press();
        let until = Instant::now() + Duration::from_secs(5);
        while rig.open_now() == 0 {
            assert!(Instant::now() < until, "{host}: no click");
            std::thread::sleep(Duration::from_millis(1));
        }
        rig.press();
        hold(true);
        if host.starts_with("baseos") {
            assert_eq!(rig.open_now(), 0, "{host}: the click still holds the chip");
            std::thread::sleep(Duration::from_millis(200));
            assert_eq!((rig.open_now(), rig.opens()), (0, 1), "{host}: something opened it again");
        }
    }

    /// Reported on an RG35XX SP with BaseOS: the speaker crackled on the shelf at every volume, and stopped once the
    /// charging screen was up. The silent stream stayed open for a minute after every press, and with it the chip's
    /// speaker amplifier stayed powered. Where the stream goes straight to the chip it closes soon after the last sound;
    /// moving on after a short look at a game still finds it open. PipeWire and Bluetooth, slow to open, keep the minute.
    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn a_quiet_shelf_lets_the_sound_chip_rest_and_keeps_pipewire_and_bluetooth_warm() {
        let Ok(host) = std::env::var("POCKETUI_TEST_SOUND_HOST") else {
            return crate::testutil::on_sound_hosts("ui_sound::tests::a_quiet_shelf_lets_the_sound_chip_rest_and_keeps_pipewire_and_bluetooth_warm", &[]);
        };
        let rig = Rig::start(true);
        let (mut last_input, mut warm) = (Instant::now(), false);
        // What the event loop does every turn: the lease from the last input, only a change is sent.
        let mut turns = |last_input: Instant, time: Duration, until: &dyn Fn() -> bool| {
            let end = Instant::now() + time;
            while Instant::now() < end && !until() {
                let now = warm_until(last_input, Instant::now()).is_some();
                if std::mem::replace(&mut warm, now) != now {
                    rig.tx.send(Msg::Warm(now)).unwrap();
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        for _ in 0..4 {
            last_input = Instant::now();
            rig.press();
            turns(last_input, Duration::from_millis(700), &|| false);
        }
        assert_eq!((rig.opens(), rig.open_now()), (1, 1), "{host}: browsing plays through one stream");
        if ["pipewire", "baseos-bluetooth"].contains(&host.as_str()) {
            turns(last_input, KEEP_OPEN * 2, &|| rig.open_now() == 0);
            assert_eq!((rig.opens(), rig.open_now()), (1, 1), "{host}: a pause to read keeps the stream");
            assert_eq!(warm_until(last_input, Instant::now()), Some(last_input + WARM_LEASE), "{host}");
        } else {
            turns(last_input, crate::testutil::timeout(KEEP_OPEN * 4), &|| rig.open_now() == 0);
            let took = last_input.elapsed();
            assert_eq!(rig.open_now(), 0, "{host}: the stream still holds the chip {took:?} after the last press");
            turns(last_input, Duration::from_millis(500), &|| false);
            assert_eq!(rig.opens(), 1, "{host}: nothing opens the chip again without a sound");
            // The next press is heard, on a new stream.
            let heard = rig.loud_writes.load(Ordering::SeqCst);
            last_input = Instant::now();
            rig.press();
            turns(last_input, crate::testutil::timeout(Duration::from_secs(2)), &|| rig.loud_writes.load(Ordering::SeqCst) > heard);
            assert!(rig.loud_writes.load(Ordering::SeqCst) > heard, "{host}: the press after a rest is silent");
            assert_eq!(rig.opens(), 2, "{host}");
        }
        // An open warm stream outlives its sender: closed first, or the mixer thread never ends.
        rig.tx.send(Msg::Stop(false)).unwrap();
        rig.finish();
    }

    /// PaperPlaneOS names the output it wants: the short lease only on its own speaker and jack. HDMI and the headphones' loopback are
    /// slow to open and keep the minute. Its volume lives in an ALSA control behind a shell script, so nothing asks for it again and
    /// again, warm or not.
    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn paperplane_rests_the_chip_but_keeps_the_tv_and_headphones_warm() {
        crate::audio_target::testing::on_paperplane(|pp| {
            let lease = |what: &str| {
                std::thread::sleep(ROUTE_CHECK + Duration::from_millis(20));
                let t = Instant::now();
                warm_until(t, t).unwrap_or_else(|| panic!("{what}: not warm right after a press")) - t
            };
            assert_eq!(lease("speaker"), KEEP_OPEN);
            pp.tv(true);
            assert_eq!(lease("TV"), WARM_LEASE);
            pp.headphones(true);
            assert_eq!(lease("headphones"), WARM_LEASE);
            pp.headphones(false);
            pp.tv(false);
            assert_eq!(lease("speaker again"), KEEP_OPEN);
            assert!(!mute_check_while_warm(), "a warm shelf asks the volume script again and again");
            assert!(crate::system_ctl::Hw::volume_is_costly(&crate::system_ctl::RealHw::system()), "Quick settings ask it every 2 s");
        });
    }

    #[test]
    fn the_lease_ends_at_the_moment_it_names() {
        let t = Instant::now();
        for (chip, lease) in [(true, KEEP_OPEN), (false, WARM_LEASE)] {
            for since in [Duration::ZERO, lease / 2, lease - Duration::from_millis(1)] {
                assert_eq!(warm_until_for(t, t + since, || chip), Some(t + lease), "chip {chip}, {since:?} after the press");
            }
            assert_eq!(warm_until_for(t, t + lease, || chip), None, "chip {chip}: the event loop wakes then and lets go");
        }
        assert_eq!(warm_until_for(t, t + WARM_LEASE * 2, || panic!("a long idle shelf asks for no route")), None);
    }

    /// The warm shelf's repeated mute check started `pactl` twice every 1.5 s. Without PipeWire that is a shell script:
    /// BaseOS and the Brick answer from their state files (and a mute still closes the stream), dArkOS is asked once.
    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn a_warm_shelf_asks_pactl_again_and_again_only_where_pipewire_runs() {
        use crate::system_ctl::Hw;
        use std::sync::atomic::AtomicUsize;
        let Ok(host) = std::env::var("POCKETUI_TEST_SOUND_HOST") else {
            return crate::testutil::on_sound_hosts("ui_sound::tests::a_warm_shelf_asks_pactl_again_and_again_only_where_pipewire_runs", &[]);
        };
        struct Counted(Arc<AtomicUsize>);
        impl MixerOutput for Counted {
            fn ring(&self) -> Option<crate::audio::Ring> { None }
            fn name(&self) -> &'static str { "counted test stream" }
            fn latency_us(&mut self) -> u64 { 0 }
            fn write(&mut self, _: &[i16]) -> bool { std::thread::sleep(Duration::from_millis(1)); true }
        }
        impl Drop for Counted {
            fn drop(&mut self) { self.0.fetch_sub(1, Ordering::SeqCst); }
        }
        let dir = std::path::PathBuf::from(std::env::var_os("POCKETUI_TEST_SOUND_DIR").unwrap());
        let asked = || std::fs::read_to_string(dir.join("pactl.log")).unwrap().lines().count();
        let wait = |what: &str, done: &dyn Fn() -> bool| {
            let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(5));
            while !done() {
                assert!(Instant::now() < end, "{host}: {what}; pactl was asked {} times", asked());
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let open = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = sync_channel(16);
        let (quantum, _quantum_rx) = sync_channel(32);
        let o = open.clone();
        let check = MuteCheck { fresh: Duration::from_millis(20), while_warm: mute_check_while_warm };
        let mixer = std::thread::spawn(move || {
            mixer_with(rx, move |_| { o.fetch_add(1, Ordering::SeqCst); Some(Counted(o.clone())) }, check_audible, quantum, Some(0), check, || true);
        });
        tx.send(Msg::Warm(true)).unwrap();
        wait("the warm stream opens", &|| open.load(Ordering::SeqCst) == 1);
        let files = host.starts_with("baseos") || host == "brick";
        if host == "pipewire" {
            wait("PipeWire's sink is looked at again", &|| asked() >= 8);
        } else {
            std::thread::sleep(Duration::from_millis(600));
            assert_eq!(asked(), if files { 0 } else { 2 }, "{host}: programs started by a warm shelf");
        }
        if files {
            let marker = dir.join("state").join(if host == "brick" { "brick-muted" } else { "baseos-muted" });
            std::fs::write(&marker, "").unwrap();
            wait("a mute closes the warm stream", &|| open.load(Ordering::SeqCst) == 0);
            std::fs::remove_file(&marker).unwrap();
            wait("the unmute opens it", &|| open.load(Ordering::SeqCst) == 1);
        }
        if host.starts_with("baseos") {
            // Quick settings look at the level every 2 s while they are open.
            let hw = crate::system_ctl::RealHw::with_root(dir.join("root"));
            assert_eq!((hw.volume(), hw.muted()), (Some(40), Some(false)));
            assert_eq!(asked(), 0, "{host}: quick settings read the files too");
        }
        tx.send(Msg::Stop(false)).unwrap();
        drop(tx);
        mixer.join().unwrap();
    }

    /// The Odin's log showed "AAudio opened" every 3 s. Nothing was playing: a script pressed keys on a muted handheld,
    /// and every press found the mute answer older than `MUTE_FRESH`, opened the output beside a new check and closed it
    /// again at once when the check said muted. An idle shelf (no sound asked) never opened anything.
    #[test]
    fn an_idle_shelf_opens_no_output_while_nothing_is_played() {
        for audible in [true, false] {
            let rig = Rig::start(audible);
            std::thread::sleep(Duration::from_millis(500));
            assert_eq!(rig.opens(), 0, "audible {audible}: no sound asked, no stream opened");
            rig.finish();
        }
    }

    #[test]
    fn a_muted_handheld_opens_no_stream_for_key_presses_after_the_first() {
        let rig = Rig::start(false);
        // Ten presses, each after the 20 ms the mute answer stays fresh (1.5 s in the app: a press every 2 to 5 s).
        for _ in 0..10 {
            rig.press();
            std::thread::sleep(Duration::from_millis(60));
        }
        assert!(rig.opens() <= 1, "a muted sink learned at the first press: {} streams opened for ten presses", rig.opens());
        assert_eq!(rig.active.load(Ordering::SeqCst), 0, "nothing is left open");
        assert_eq!(rig.loud_writes.load(Ordering::SeqCst), 0, "and nothing was played");
        rig.finish();
    }

    /// Reported on an RG40XX V (H700): "static noise even when volume is set to zero and moving around the menu with
    /// dpad produces faint ticks". On the H700 every open stream powers the speaker amplifier (DAPM), so a stream opened
    /// at 0 % is heard as hiss and open/close pops. The mixer opened one beside the mute check whenever it had no answer
    /// yet: at warm-up after the start, and for the first press. A sink at 0 now opens nothing, not even once.
    #[test]
    fn a_sink_at_zero_opens_no_stream_for_warm_up_or_presses_not_even_the_first() {
        let rig = Rig::start(false);
        rig.tx.send(Msg::Warm(true)).unwrap();
        for _ in 0..10 {
            rig.press();
            std::thread::sleep(Duration::from_millis(30));
        }
        rig.tx.send(Msg::Warm(false)).unwrap();
        rig.tx.send(Msg::Warm(true)).unwrap();
        std::thread::sleep(Duration::from_millis(150));
        assert!(rig.checks.load(Ordering::SeqCst) > 0, "the sink was asked");
        assert_eq!(rig.opens(), 0, "warm-up and ten presses at 0 % opened {} streams", rig.opens());
        assert_eq!(rig.loud_writes.load(Ordering::SeqCst), 0);
        rig.finish();
    }

    /// Warm-up and ten presses with the mute check reading `read`, through the real check thread: streams opened.
    fn opens_with_check(read: fn() -> (Option<(u32, bool)>, Option<bool>)) -> usize {
        use std::sync::atomic::AtomicUsize;
        struct Quiet;
        impl MixerOutput for Quiet {
            fn ring(&self) -> Option<crate::audio::Ring> { None }
            fn name(&self) -> &'static str { "quiet test stream" }
            fn latency_us(&mut self) -> u64 { 0 }
            fn write(&mut self, _: &[i16]) -> bool { std::thread::sleep(Duration::from_millis(1)); true }
        }
        let opens = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = sync_channel(16);
        let (quantum, _quantum_rx) = sync_channel(32);
        let o = opens.clone();
        let mixer = std::thread::spawn(move || {
            mixer_with(rx, move |_| { o.fetch_add(1, Ordering::SeqCst); Some(Quiet) }, move || check_audible_from(read), quantum, Some(0), Duration::from_millis(20), || true);
        });
        tx.send(Msg::Warm(true)).unwrap();
        for _ in 0..10 {
            tx.send(Msg::Play(Sound::Nav, 1.0, false, Instant::now(), Duration::ZERO)).unwrap();
            std::thread::sleep(Duration::from_millis(30));
        }
        tx.send(Msg::Warm(false)).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        drop(tx);
        mixer.join().unwrap();
        opens.load(Ordering::SeqCst)
    }

    /// RG40XX V, still static and ticks at 0 %: when `pactl` gives no answer (a busy H700 times it out), the
    /// mute check said audible and the mixer opened a stream at 0 %; the H700 worker then keeps the speaker route, and
    /// its amplifier, powered for the open stream. With the worker's own read of the sink at 0 % nothing opens; with
    /// no such read (any other device) an unknown sink still decides by playing.
    #[test]
    fn an_unanswered_mute_check_at_zero_on_h700_opens_no_stream() {
        assert_eq!(opens_with_check(|| (None, Some(true))), 0, "the H700 worker read 0 %: no stream on a guess");
        assert!(opens_with_check(|| (None, None)) > 0, "no worker read: unknown stays audible");
        assert!(opens_with_check(|| (None, Some(false))) > 0, "the worker read it audible");
        assert_eq!(opens_with_check(|| (Some((0, false)), Some(false))), 0, "a real answer wins over the worker's older read");
    }

    /// A sink heard audible before a sleep and at 0 % after it: the old answer opened the warm stream at once on the
    /// wake, before a new check could say silent (on an H700 that powers the amplifier). After the sleep the mixer asks
    /// first.
    #[test]
    fn an_answer_from_before_a_sleep_opens_nothing_after_it() {
        let rig = Rig::start(true);
        rig.tx.send(Msg::Warm(true)).unwrap();
        let t = Instant::now();
        while rig.opens() == 0 && t.elapsed() < crate::testutil::timeout(Duration::from_secs(2)) {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(rig.opens(), 1, "warm and audible before the sleep");
        let (ack, acked) = sync_channel(1);
        rig.tx.send(Msg::CloseForSleep(ack)).unwrap();
        acked.recv_timeout(crate::testutil::timeout(Duration::from_secs(2))).expect("closed for the sleep");
        rig.audible.store(false, Ordering::SeqCst);
        rig.tx.send(Msg::Warm(true)).unwrap();
        rig.press();
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(rig.opens(), 1, "nothing opened after the wake on the answer from before it");
        rig.tx.send(Msg::Warm(false)).unwrap();
        rig.finish();
    }

    /// The H700 worker's read of the sink from before a sleep stood in for an unanswered check after it, although the
    /// output or its level may have changed meanwhile (Bluetooth gone, the codec at 0 %). CloseForSleep forgets it.
    #[test]
    #[cfg(any(target_os = "linux", target_os = "emscripten", all(target_os = "android", feature = "handheld")))]
    fn close_for_sleep_forgets_the_h700_workers_read() {
        crate::h700_volume::remember_read_for_test(true, false);
        let rig = Rig::start(true);
        let (ack, acked) = sync_channel(1);
        rig.tx.send(Msg::CloseForSleep(ack)).unwrap();
        acked.recv_timeout(crate::testutil::timeout(Duration::from_secs(2))).expect("closed for the sleep");
        assert!(!crate::h700_volume::has_read_for_test(), "the read from before the sleep is gone");
        rig.finish();
    }

    /// The other side of not opening before an answer: an audible sink still opens for warm-up without any press, and
    /// its very first press is heard without a poll interval's wait.
    #[test]
    fn an_audible_sink_opens_for_warm_up_and_its_first_press_is_heard() {
        let rig = Rig::start(true);
        rig.tx.send(Msg::Warm(true)).unwrap();
        let t = Instant::now();
        while rig.opens() == 0 && t.elapsed() < crate::testutil::timeout(Duration::from_secs(2)) {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(rig.opens(), 1, "warm-up opened once the answer said audible");
        // A warm stream never closes by itself; let go of it so the mixer can end with its sender.
        rig.tx.send(Msg::Warm(false)).unwrap();
        rig.finish();
        let rig = Rig::start(true);
        let t = Instant::now();
        rig.press();
        while rig.loud_writes.load(Ordering::SeqCst) == 0 && t.elapsed() < crate::testutil::timeout(Duration::from_secs(2)) {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(rig.loud_writes.load(Ordering::SeqCst) > 0, "the first press is heard");
        assert!(t.elapsed() < crate::testutil::timeout(Duration::from_millis(200)), "without a poll interval's wait: {:?}", t.elapsed());
        rig.finish();
    }

    #[test]
    fn the_first_press_after_unmuting_still_makes_its_sound() {
        let rig = Rig::start(false);
        rig.press();
        std::thread::sleep(Duration::from_millis(100));
        rig.press();
        std::thread::sleep(Duration::from_millis(100));
        let opened = rig.opens();
        rig.audible.store(true, Ordering::SeqCst);
        let t = Instant::now();
        rig.press();
        while rig.loud_writes.load(Ordering::SeqCst) == 0 && t.elapsed() < crate::testutil::timeout(Duration::from_secs(2)) {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(rig.loud_writes.load(Ordering::SeqCst) > 0, "the press after unmuting is heard, not swallowed");
        assert_eq!(rig.opens(), opened + 1, "one stream for it");
        // Still well below the 1500 ms mute-freshness / poll interval, with headroom for a loaded gate host.
        assert!(t.elapsed() < crate::testutil::timeout(Duration::from_millis(200)), "and without a poll interval's wait: {:?}", t.elapsed());
        rig.finish();
    }

    #[test]
    fn a_game_starting_drops_the_sounds_that_wait_for_a_mute_answer() {
        let rig = Rig::start(false);
        rig.press();
        std::thread::sleep(Duration::from_millis(100));
        // Hold the mute check open while Stop arrives so the test always exercises the held-sound path instead of
        // racing an instant mock answer before Msg::Stop(true) reaches the mixer thread.
        let before_checks = rig.checks.load(Ordering::SeqCst);
        *rig.hold_check.0.lock().unwrap() = true;
        rig.audible.store(true, Ordering::SeqCst);
        rig.press();
        let wait_start = Instant::now();
        while rig.checks.load(Ordering::SeqCst) == before_checks && wait_start.elapsed() < crate::testutil::timeout(Duration::from_secs(2)) {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(rig.checks.load(Ordering::SeqCst) > before_checks, "the press started a mute check");
        rig.tx.send(Msg::Stop(true)).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        *rig.hold_check.0.lock().unwrap() = false;
        rig.hold_check.1.notify_all();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(rig.loud_writes.load(Ordering::SeqCst), 0, "a sound held for the check did not play after the stop");
        rig.finish();
    }

    #[test]
    fn moving_the_selection_ticks() {
        for b in [Button::Up, Button::Down, Button::Left, Button::Right, Button::L1, Button::R1] {
            assert_eq!(sound_for(Input::Press(b), at(1), at(2), false), Some(Sound::Nav), "{b:?}");
        }
        assert_eq!(sound_for(Input::Repeat(Button::Down), at(2), at(3), false), Some(Sound::Nav), "held");
    }

    #[test]
    fn nothing_moves_nothing_sounds() {
        // The end of a list, B on Home, a release.
        assert_eq!(sound_for(Input::Press(Button::Down), at(5), at(5), false), None);
        assert_eq!(sound_for(Input::Press(CANCEL), at(0), at(0), false), None);
        assert_eq!(sound_for(Input::Press(CONFIRM), at(0), at(0), false), None);
        assert_eq!(sound_for(Input::Release(Button::Down), at(5), at(5), false), None);
    }

    #[test]
    fn a_and_b_confirm_and_go_back() {
        assert_eq!(sound_for(Input::Press(CONFIRM), at(1), at(2), false), Some(Sound::Confirm));
        assert_eq!(sound_for(Input::Press(CANCEL), at(2), at(1), false), Some(Sound::Back));
        // Y stars a game.
        assert_eq!(sound_for(Input::Press(Button::West), at(1), at(2), false), Some(Sound::Confirm));
    }

    #[test]
    fn menus_and_the_switcher_have_their_own_sound() {
        // HOME tap in a game, HOME tap on the shelf, SELECT on the shelf: all on release.
        assert_eq!(sound_for(Input::Release(Button::Mode), at(1), over(Overlay::PauseMenu, 7), false), Some(Sound::Menu));
        assert_eq!(sound_for(Input::Release(Button::Mode), at(1), over(Overlay::QuickSettings, 7), false), Some(Sound::Menu));
        assert_eq!(sound_for(Input::Release(Button::Select), at(1), over(Overlay::Switcher, 7), false), Some(Sound::Switcher));
        // SELECT let go on the shelf: the search, which is a page, not an overlay; as A on the Search row.
        assert_eq!(sound_for(Input::Release(Button::Select), at(1), at(2), false), Some(Sound::Confirm));
        assert_eq!(sound_for(Input::Release(Button::Select), at(1), at(1), false), None, "nothing opened, nothing heard");
        // Y let go on the Lens cleared a facet; with nothing to clear it is silent.
        assert_eq!(sound_for(Input::Release(Button::West), at(1), at(2), false), Some(Sound::Confirm));
        assert_eq!(sound_for(Input::Release(Button::West), at(1), at(1), false), None);
        // SELECT in the pause menu opens the switcher over it.
        assert_eq!(sound_for(Input::Press(Button::Select), over(Overlay::PauseMenu, 1), over(Overlay::Switcher, 7), false), Some(Sound::Switcher));
    }

    #[test]
    fn the_power_menu_sounds_like_a_menu_even_over_the_pause_menu() {
        assert_eq!(sound_for(Input::Press(Button::Power), over(Overlay::PauseMenu, 1), over(Overlay::PowerMenu, 7), false), Some(Sound::Menu));
        assert_eq!(sound_for(Input::Press(Button::Power), at(1), over(Overlay::PowerMenu, 7), false), Some(Sound::Menu));
        // B or the power button closes it: back. A on an entry: confirm.
        assert_eq!(sound_for(Input::Press(CANCEL), over(Overlay::PowerMenu, 3), over(Overlay::PauseMenu, 1), false), Some(Sound::Back));
        assert_eq!(sound_for(Input::Press(Button::Power), over(Overlay::PowerMenu, 3), at(1), false), Some(Sound::Back));
        assert_eq!(sound_for(Input::Press(CONFIRM), over(Overlay::PowerMenu, 3), at(1), false), Some(Sound::Confirm));
        // Moving inside it ticks.
        assert_eq!(sound_for(Input::Press(Button::Down), over(Overlay::PowerMenu, 3), over(Overlay::PowerMenu, 4), false), Some(Sound::Nav));
    }

    #[test]
    fn closing_a_menu_goes_back_unless_something_was_chosen() {
        assert_eq!(sound_for(Input::Press(CANCEL), over(Overlay::QuickSettings, 3), at(1), false), Some(Sound::Back));
        assert_eq!(sound_for(Input::Press(Button::Mode), over(Overlay::QuickSettings, 3), at(1), false), Some(Sound::Back));
        // B in the switcher opened from the pause menu: back to the menu.
        assert_eq!(sound_for(Input::Press(CANCEL), over(Overlay::Switcher, 3), over(Overlay::PauseMenu, 1), false), Some(Sound::Back));
        // A on a game in the switcher on the shelf.
        assert_eq!(sound_for(Input::Press(CONFIRM), over(Overlay::Switcher, 3), at(1), false), Some(Sound::Confirm));
    }

    #[test]
    fn the_volume_keys_tick() {
        assert_eq!(sound_for(Input::VolumeStep, at(1), at(1), false), Some(Sound::Volume));
        // Not when they changed the brightness (nothing on screen of ours moves either).
        assert_eq!(sound_for(Input::Press(Button::VolUp), at(1), at(1), false), None);
    }

    #[test]
    fn a_refusal_sounds_like_one() {
        // A on Load with an empty slot: nothing moves.
        assert_eq!(sound_for(Input::Press(CONFIRM), over(Overlay::PauseMenu, 1), over(Overlay::PauseMenu, 1), true), Some(Sound::Error));
        // Save changes failed, and the page changed back to the list anyway.
        assert_eq!(sound_for(Input::Press(CONFIRM), over(Overlay::PauseMenu, 1), over(Overlay::PauseMenu, 2), true), Some(Sound::Error));
    }

    fn shelf() -> Ctx {
        Ctx { config: Config::default(), in_game: false, pause_menu: false, asleep: false }
    }

    #[test]
    fn sounds_play_on_the_shelf_by_default() {
        assert!(allowed(&shelf()));
    }

    #[test]
    fn never_during_play_only_in_the_pause_menu() {
        assert!(!allowed(&Ctx { in_game: true, ..shelf() }), "playing");
        assert!(allowed(&Ctx { in_game: true, pause_menu: true, ..shelf() }), "paused");
    }

    #[test]
    fn not_asleep_or_switched_off() {
        assert!(!allowed(&Ctx { asleep: true, ..shelf() }));
        assert!(!allowed(&Ctx { asleep: true, in_game: true, pause_menu: true, ..shelf() }));
        assert!(!allowed(&Ctx { config: Config { on: false, ..Config::default() }, ..shelf() }));
        assert!(!allowed(&Ctx { config: Config { volume: 0, ..Config::default() }, ..shelf() }));
    }

    #[test]
    fn nothing_plays_into_a_muted_or_silent_speaker() {
        assert!(audible(Some((5, false))));
        assert!(!audible(Some((5, true))), "muted");
        assert!(!audible(Some((0, false))), "at 0");
        assert!(audible(None), "unknown: the sink itself still decides");
    }

    #[test]
    fn config_defaults_to_on_and_quiet_and_is_remembered() {
        let dir = TestDir::new("sounds");
        let c = Config::load(&dir);
        assert!(c.on, "on by default");
        assert!(c.volume >= 1 && c.volume < MAX_VOLUME, "audible but not at full UI volume by default: {}", c.volume);
        let chosen = Config { on: false, volume: 7 };
        chosen.save(&dir);
        assert_eq!(Config::load(&dir), chosen);
        std::fs::write(dir.join(CONFIG_FILE), "{\"on\": false}").unwrap();
        assert_eq!(Config::load(&dir), Config { on: false, volume: default_volume() }, "a missing field keeps its default");
    }

    #[test]
    fn volume_steps_stay_audible_and_in_range() {
        let mut c = Config { on: true, volume: 2 };
        c.step(-1);
        c.step(-1);
        assert_eq!(c.volume, 1, "the bottom step is still audible; Off is the switch");
        for _ in 0..20 {
            c.step(1);
        }
        assert_eq!(c.volume, MAX_VOLUME);
    }

    /// RG40XX V tester: "I cannot set menu sound to off, minimum is 10%". Left went down to 10 % and stopped there;
    /// only A switched the sounds off. Left at 10 % is Off now, Right from Off is 10 %, and the row says so.
    #[test]
    fn left_on_the_lowest_step_turns_menu_sounds_off_and_right_brings_them_back() {
        let mut c = Config { on: true, volume: 2 };
        c.slide(-1);
        assert_eq!((c.on, c.label()), (true, "10%".to_string()));
        c.slide(-1);
        assert_eq!((c.on, c.label()), (false, "Off".to_string()), "Left below 10 % is Off");
        c.slide(-1);
        assert!(!c.on, "Left at Off stays off");
        c.slide(1);
        assert_eq!((c.on, c.label()), (true, "10%".to_string()), "Right from Off is the lowest step");
        for _ in 0..20 {
            c.slide(1);
        }
        assert_eq!((c.on, c.volume), (true, MAX_VOLUME));
        // Off by A at any level, then Right: on at 10 %, never a jump to the old level plus one.
        let mut c = Config { on: false, volume: 7 };
        c.slide(1);
        assert_eq!((c.on, c.volume), (true, 1));
    }

    #[test]
    fn every_sound_is_short_and_starts_and_ends_silent() {
        for s in ALL {
            let pcm = synth(s);
            let ms = pcm.len() as u32 * 1000 / RATE;
            // A disc spinning up and a CRT coming on take longer than a click; still under a second.
            // The media sounds (a slide before the click, a disc spinning up) take longer than a menu tick.
            let longest = if matches!(s, Sound::CaseOpen | Sound::BoxOpen | Sound::CartIn | Sound::DiscIn | Sound::DiscShut | Sound::CardIn | Sound::CrtOn | Sound::WrapTear)
                || is_ritual_sound(s)
            {
                1200
            } else {
                450
            };
            assert!(ms > 10 && ms <= longest, "{s:?}: {ms} ms");
            // No click: the files fade in over 2 ms and out over up to 30 ms, from and to exactly zero.
            let edge = RATE as usize / 1000;
            assert!(pcm[0].unsigned_abs() < 100, "{s:?} first {}", pcm[0]);
            for v in &pcm[pcm.len() - edge..] {
                assert!(v.unsigned_abs() < 2000, "{s:?} edge {v}");
            }
            let peak = pcm.iter().map(|v| v.unsigned_abs()).max().unwrap();
            // `DiscIn`'s second part keeps its level: the clunk under the disc's hit.
            // The TV's static is meant to sit well under everything else (a hiss before the picture, not an event).
            let least = match s {
                Sound::DiscShut => 6000,
                Sound::TvStatic => 2000,
                // These recordings carry their level through the movement, with less of it in a single sample.
                // The 5.25-inch drive's latch knocks twice and its motor runs on.
                Sound::NesSlide | Sound::NesPress | Sound::NesDoorShut | Sound::TrayOpen | Sound::Floppy525In => {
                    let rms = loudest_rms_db(&pcm);
                    assert!((-24.0..=-18.0).contains(&rms), "{s:?}: loudest 50 ms at {rms:.1} dBFS");
                    10000
                }
                _ => 16000,
            };
            assert!(peak > least && peak <= 28500, "{s:?}: peak {peak} (-1 dBFS is 29204)");
        }
    }

    #[test]
    fn the_shutter_at_the_cores_rate_keeps_its_length_and_level() {
        let (a, b) = (synth(Sound::Shutter), synth_at(Sound::Shutter, 32_000));
        let ms = |n: usize, rate: u32| n as u32 * 1000 / rate;
        assert!(ms(a.len(), RATE).abs_diff(ms(b.len(), 32_000)) <= 1, "{} vs {}", a.len(), b.len());
        let peak = |v: &[i16]| v.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!(peak(&b) as f32 > peak(&a) as f32 * 0.8, "{} vs {}", peak(&b), peak(&a));
    }

    /// (blip, intended length in ms: min, max)
    const BLIPS: [(Sound, u32, u32); 5] = [(Sound::Nav, 25, 40), (Sound::Confirm, 60, 90), (Sound::Back, 60, 90), (Sound::Menu, 80, 120), (Sound::Error, 90, 130)];

    #[test]
    fn retro_blips_are_short_clean_quiet_and_as_loud_as_the_samples() {
        for (s, min, max) in BLIPS {
            let b = blip(s).unwrap();
            let ms = b.len() as u32 * 1000 / RATE;
            assert!((min..=max).contains(&ms), "{s:?}: {ms} ms");
            assert!(b[0].unsigned_abs() < 100, "{s:?} first {}", b[0]);
            assert!(b[b.len() - 1].unsigned_abs() < 100, "{s:?} last {}", b[b.len() - 1]);
            let peak = b.iter().map(|v| v.unsigned_abs()).max().unwrap();
            assert!(peak <= 29204, "{s:?}: peak {peak} is over -1 dBFS");
            let (rb, rf) = (loudest_rms_db(&b), loudest_rms_db(&synth(s)));
            assert!(rb <= rf && rb >= rf - 4.0, "{s:?}: blip {rb:.1} dB vs file {rf:.1} dB");
        }
        assert!(blip(Sound::Volume).is_none() && blip(Sound::Switcher).is_none());
    }

    #[test]
    fn retro_picks_the_blip_by_the_style_and_nothing_else() {
        for s in RETRO_SOUNDS {
            assert_ne!(bank_index(s, true), bank_index(s, false), "{s:?}");
            assert!(bank_index(s, true) < ALL.len() + RETRO_SOUNDS.len());
        }
        for s in ALL.iter().filter(|s| !RETRO_SOUNDS.contains(s)) {
            assert_eq!(bank_index(*s, true), bank_index(*s, false), "{s:?} keeps its file");
        }
    }

    /// Prints the level table and writes the WAVs: `POCKETUI_BLIP_DIR=/dir cargo test --profile gate --lib retro_blip_table -- --ignored --nocapture`.
    #[test]
    #[ignore = "writes the blips' level table and WAV files for listening"]
    fn retro_blip_table() {
        println!("| sound | file peak | file RMS (50 ms) | file ms | blip peak | blip RMS (50 ms) | blip ms |\n|---|---|---|---|---|---|---|");
        for (s, _, _) in BLIPS {
            let (f, b) = (synth(s), blip(s).unwrap());
            let peak = |v: &[i16]| 20.0 * (v.iter().map(|x| x.unsigned_abs()).max().unwrap() as f32 / 32768.0).log10();
            println!("| {s:?} | {:.1} | {:.1} | {} | {:.1} | {:.1} | {} |", peak(&f), loudest_rms_db(&f), f.len() * 1000 / RATE as usize, peak(&b), loudest_rms_db(&b), b.len() * 1000 / RATE as usize);
            if let Some(dir) = std::env::var_os("POCKETUI_BLIP_DIR") {
                let mut w = Vec::new();
                let n = b.len() as u32 * 2;
                w.extend(b"RIFF");
                w.extend((36 + n).to_le_bytes());
                w.extend(b"WAVEfmt ");
                w.extend(16u32.to_le_bytes());
                w.extend([1, 0, 1, 0]);
                w.extend(RATE.to_le_bytes());
                w.extend((RATE * 2).to_le_bytes());
                w.extend([2, 0, 16, 0]);
                w.extend(b"data");
                w.extend(n.to_le_bytes());
                for v in &b {
                    w.extend(v.to_le_bytes());
                }
                let name = format!("{}.wav", format!("{s:?}").to_lowercase());
                std::fs::write(std::path::Path::new(&dir).join(name), w).unwrap();
            }
        }
    }

    #[test]
    fn the_sounds_differ_from_each_other() {
        for (i, a) in ALL.iter().enumerate() {
            for b in &ALL[i + 1..] {
                assert_ne!(synth(*a), synth(*b), "{a:?} = {b:?}");
            }
        }
    }

    #[test]
    fn ui_volume_is_quieter_by_default_and_louder_by_step() {
        let gains: Vec<f32> = (1..=MAX_VOLUME).map(|volume| Config { on: true, volume }.gain()).collect();
        assert!(gains.windows(2).all(|w| w[0] < w[1]), "{gains:?}");
        assert_eq!(gains[MAX_VOLUME as usize - 1], 1.0);
        let default = Config::default().gain();
        assert!(default > 0.3 && default < 0.6, "{default}");
        assert_eq!(Config { on: true, volume: 0 }.gain(), 0.0);
    }

    #[test]
    fn the_mixer_adds_voices_clamps_and_drops_finished_ones() {
        let bank = vec![vec![1000i16; CHUNK_FRAMES + 44], vec![20000i16; 100]];
        let v = |sound| Voice { sound, pos: 0, gain: 1.0, wait: 0 };
        let mut voices = vec![v(0), v(1), v(1)];
        let mut chunk = vec![0i16; CHUNK_FRAMES * 2];
        mix(&mut chunk, &mut voices, &bank);
        assert_eq!(&chunk[..2], &[i16::MAX, i16::MAX], "41000 is clamped, both channels");
        assert_eq!(chunk[110 * 2], 1000, "the short ones have ended");
        assert_eq!(voices, vec![Voice { sound: 0, pos: CHUNK_FRAMES, gain: 1.0, wait: 0 }]);
        mix(&mut chunk, &mut voices, &bank);
        assert_eq!(chunk[43 * 2 + 1], 1000);
        assert_eq!(chunk[44 * 2], 0, "then silence");
        assert!(voices.is_empty());
    }

    /// BaseOS on a TV: the menu's sounds follow the volume and mute like the game's (`audio::output_gain`), whole again
    /// on the panel. Red before: menu clicks played at full level on the TV even when muted.
    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn menu_sounds_on_the_tv_follow_volume_and_mute() {
        const CHILD: &str = "POCKETUI_TEST_HDMI_MENU_GAIN";
        let Some(dir) = std::env::var_os(CHILD) else {
            let dir = TestDir::new("hdmi-menu-gain");
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["ui_sound::tests::menu_sounds_on_the_tv_follow_volume_and_mute", "--exact"])
                .env(CHILD, &*dir)
                .env("POCKETUI_HOST", "baseos")
                .env("BASEOS_RUN", dir.join("run"))
                .env("BASEOS_STATE", dir.join("state"))
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let (run, state) = (dir.join("run"), dir.join("state"));
        std::fs::create_dir_all(&run).unwrap();
        std::fs::create_dir_all(&state).unwrap();
        let level = |route: &str, pct: u8, muted: bool| {
            std::fs::write(run.join("audio-route"), format!("{route}\n")).unwrap();
            std::fs::write(state.join("baseos-volume"), format!("{pct}\n")).unwrap();
            if muted { std::fs::write(state.join("baseos-muted"), "").unwrap(); } else { let _ = std::fs::remove_file(state.join("baseos-muted")); }
            std::thread::sleep(Duration::from_millis(150));
            let bank = vec![vec![10_000i16; CHUNK_FRAMES]];
            let mut voices = vec![Voice { sound: 0, pos: 0, gain: 1.0, wait: 0 }];
            let mut chunk = vec![0i16; CHUNK_FRAMES * 2];
            mix(&mut chunk, &mut voices, &bank);
            chunk[0]
        };
        assert_eq!(level("ahubhdmi", 100, false), 10_000);
        let half = level("ahubhdmi", 50, false);
        assert!(half > 0 && half < 1_000, "{half}");
        assert_eq!(level("ahubhdmi", 70, true), 0, "muted on the TV");
        assert_eq!(level("audiocodec", 50, false), 10_000, "the panel's speaker has its own mixer");
    }

    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn ui_sound_reopens_stream_on_usb_hotplug_and_applies_softvol_gain() {
        const CHILD: &str = "POCKETUI_TEST_USB_MENU_GAIN";
        if let Some(dir) = std::env::var_os(CHILD) {
            let dir = std::path::PathBuf::from(dir);
            let (run, state, sys, proc) = (dir.join("run"), dir.join("state"), dir.join("sys"), dir.join("proc"));
            std::fs::create_dir_all(&run).unwrap();
            std::fs::create_dir_all(&state).unwrap();
            std::fs::create_dir_all(sys.join("card3")).unwrap();
            std::fs::create_dir_all(proc.join("card3")).unwrap();
            std::fs::write(sys.join("card3/id"), "DAC\n").unwrap();
            std::fs::write(sys.join("card3/pcmC3D0p"), "").unwrap();
            std::fs::write(proc.join("card3/usbid"), "0bda:4b11\n").unwrap();
            std::fs::write(run.join("audio-route"), "audiocodec\n").unwrap();
            std::fs::write(state.join("baseos-volume"), "50\n").unwrap();
            crate::audio_route::invalidate_digital_route_gain_cache();

            // 1a. Before mixer initialization completes (`usb-mixer` absent): menu PCM MUST be 100% digital zeros!
            let bank = vec![vec![10_000i16; CHUNK_FRAMES]];
            let mut voices = vec![Voice { sound: 0, pos: 0, gain: 1.0, wait: 0 }];
            let mut chunk = vec![0i16; CHUNK_FRAMES * 2];
            mix(&mut chunk, &mut voices, &bank);
            assert!(chunk.iter().all(|&s| s == 0), "uninitialized USB DAC menu sound must be muted: {}", chunk[0]);

            // 1b. Confirmed mixerless USB DAC (`softvol <conn_key>` + `usb-softvol`) at 50%: scaled menu sound.
            let conn_key = crate::baseos::usb_audio_card().unwrap().conn_key;
            std::fs::write(run.join("usb-mixer"), format!("softvol {conn_key}\n")).unwrap();
            std::fs::write(run.join("usb-softvol"), format!("{conn_key}\n")).unwrap();
            crate::audio_route::invalidate_digital_route_gain_cache();
            let mut voices = vec![Voice { sound: 0, pos: 0, gain: 1.0, wait: 0 }];
            let mut chunk = vec![0i16; CHUNK_FRAMES * 2];
            mix(&mut chunk, &mut voices, &bank);
            assert!(chunk[0] > 0 && chunk[0] < 1_000, "mixerless USB DAC menu sound must scale at 50%: {}", chunk[0]);

            // 1c. 5% volume -> very quiet non-zero samples (never unattenuated 10_000).
            std::fs::write(state.join("baseos-volume"), "5\n").unwrap();
            crate::audio_route::invalidate_digital_route_gain_cache();
            let mut voices = vec![Voice { sound: 0, pos: 0, gain: 1.0, wait: 0 }];
            let mut chunk = vec![0i16; CHUNK_FRAMES * 2];
            mix(&mut chunk, &mut voices, &bank);
            assert!(chunk[0] > 0 && chunk[0] < 50, "5% softvol menu sound must stay very quiet: {}", chunk[0]);

            // 1d. Muted or 0% on HW-mixer USB DAC with a WARM POSITIVE cache (NO manual cache invalidation!)
            //     -> very next menu PCM block MUST immediately emit exact zero samples!
            std::fs::remove_file(run.join("usb-softvol")).unwrap();
            std::fs::write(run.join("usb-mixer"), format!("hw {conn_key}\n")).unwrap();
            std::fs::write(state.join("baseos-volume"), "60\n").unwrap();
            let mut warm_voices = vec![Voice { sound: 0, pos: 0, gain: 1.0, wait: 0 }];
            let mut warm_chunk = vec![0i16; CHUNK_FRAMES * 2];
            mix(&mut warm_chunk, &mut warm_voices, &bank);
            assert_eq!(warm_chunk[0], 10_000, "HW-mixer USB warm positive cache before mute");
            std::fs::write(state.join("baseos-muted"), "1\n").unwrap();
            let mut voices = vec![Voice { sound: 0, pos: 0, gain: 1.0, wait: 0 }];
            let mut chunk = vec![0i16; CHUNK_FRAMES * 2];
            mix(&mut chunk, &mut voices, &bank);
            assert!(chunk.iter().all(|&s| s == 0), "muted HW-mixer USB DAC must silence next PCM block even with warm cache");
            std::fs::remove_file(state.join("baseos-muted")).unwrap();
            let mut warm_voices2 = vec![Voice { sound: 0, pos: 0, gain: 1.0, wait: 0 }];
            let mut warm_chunk2 = vec![0i16; CHUNK_FRAMES * 2];
            mix(&mut warm_chunk2, &mut warm_voices2, &bank);
            assert_eq!(warm_chunk2[0], 10_000, "re-warmed positive cache before 0%");
            std::fs::write(state.join("baseos-volume"), "0\n").unwrap();
            let mut voices = vec![Voice { sound: 0, pos: 0, gain: 1.0, wait: 0 }];
            let mut chunk = vec![0i16; CHUNK_FRAMES * 2];
            mix(&mut chunk, &mut voices, &bank);
            assert!(chunk.iter().all(|&s| s == 0), "0% HW-mixer USB DAC must silence next PCM block even with warm cache");
            return;
        }

        // 1. Subprocess verifies real BaseOS mix() attenuation for mixerless USB-DAC.
        let dir = TestDir::new("usb-menu-gain");
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["ui_sound::tests::ui_sound_reopens_stream_on_usb_hotplug_and_applies_softvol_gain", "--exact"])
            .env(CHILD, &*dir)
            .env("POCKETUI_HOST", "baseos")
            .env("BASEOS_RUN", dir.join("run"))
            .env("BASEOS_STATE", dir.join("state"))
            .env("BASEOS_SYS_SOUND", dir.join("sys"))
            .env("BASEOS_PROC_ASOUND", dir.join("proc"))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}{}", String::from_utf8_lossy(&out.stderr));

        // 2. Live mixer_with_route reopens immediately across codec -> usb:3:0 -> codec transitions.
        use std::sync::atomic::AtomicUsize;
        struct RouteSink {
            ring: crate::audio::Ring,
            closed: Arc<AtomicUsize>,
        }
        impl MixerOutput for RouteSink {
            fn ring(&self) -> Option<crate::audio::Ring> { Some(self.ring) }
            fn write(&mut self, _: &[i16]) -> bool {
                std::thread::sleep(Duration::from_millis(2));
                true
            }
            fn name(&self) -> &'static str { "mock-usb" }
            fn latency_us(&mut self) -> u64 { 0 }
        }
        impl Drop for RouteSink {
            fn drop(&mut self) {
                self.closed.fetch_add(1, Ordering::SeqCst);
            }
        }
        let route_idx = Arc::new(AtomicUsize::new(0));
        let opened = Arc::new(AtomicUsize::new(0));
        let closed = Arc::new(AtomicUsize::new(0));
        let (r2, o2, c2) = (route_idx.clone(), opened.clone(), closed.clone());
        let (tx, rx) = sync_channel(16);
        let (q_tx, _q_rx) = sync_channel(8);
        let h = std::thread::spawn(move || {
            mixer_with_route(
                rx,
                move |ring| {
                    o2.fetch_add(1, Ordering::SeqCst);
                    Some(RouteSink { ring, closed: c2.clone() })
                },
                || {
                    let (a, b) = sync_channel(1);
                    let _ = a.send(true);
                    b
                },
                q_tx,
                Some(0),
                Duration::from_secs(10),
                || false,
                move || {
                    let key = match r2.load(Ordering::SeqCst) {
                        0 => "codec",
                        1 => "usb:3:0",
                        _ => "codec",
                    };
                    Some(Some(key.into()))
                },
            );
        });
        let play = || Msg::Play(Sound::Nav, 0.5, false, Instant::now(), Duration::ZERO);
        tx.send(play()).unwrap();
        let wait_opens = |want: usize| {
            let end = Instant::now() + Duration::from_secs(2);
            while Instant::now() < end && opened.load(Ordering::SeqCst) < want {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(opened.load(Ordering::SeqCst), want);
        };
        wait_opens(1);
        route_idx.store(1, Ordering::SeqCst);
        tx.send(play()).unwrap();
        wait_opens(2);
        assert!(closed.load(Ordering::SeqCst) >= 1, "old codec stream must close on USB plug");
        route_idx.store(2, Ordering::SeqCst);
        tx.send(play()).unwrap();
        wait_opens(3);
        assert!(closed.load(Ordering::SeqCst) >= 2, "old USB stream must close on USB unplug");
        drop(tx);
        h.join().unwrap();

        // 3. Busy USB DAC falls back to `codec` on open (backend reports opened_route = codec while desired stays usb:3:0):
        //    mixer MUST retry without any new hotplug event and move onto usb:3:0 once the DAC becomes free!
        struct FallbackSink {
            ring: crate::audio::Ring,
            actual: String,
        }
        impl MixerOutput for FallbackSink {
            fn ring(&self) -> Option<crate::audio::Ring> { Some(self.ring) }
            fn write(&mut self, _: &[i16]) -> bool {
                std::thread::sleep(Duration::from_millis(2));
                true
            }
            fn name(&self) -> &'static str { "mock-fallback" }
            fn latency_us(&mut self) -> u64 { 0 }
            fn opened_route(&self) -> Option<Option<String>> { Some(Some(self.actual.clone())) }
        }
        let open_count = Arc::new(AtomicUsize::new(0));
        let opened_usb = Arc::new(AtomicBool::new(false));
        let (oc, ou) = (open_count.clone(), opened_usb.clone());
        let (tx2, rx2) = sync_channel(16);
        let (q_tx2, _q_rx2) = sync_channel(8);
        let h2 = std::thread::spawn(move || {
            mixer_with_route_policy(
                rx2,
                move |ring| {
                    let n = oc.fetch_add(1, Ordering::SeqCst);
                    // First open fails USB and falls back to codec; second open succeeds on usb:3:0!
                    let actual = if n == 0 {
                        "codec".to_string()
                    } else {
                        ou.store(true, Ordering::SeqCst);
                        "usb:3:0".to_string()
                    };
                    Some(FallbackSink { ring, actual })
                },
                || {
                    let (a, b) = sync_channel(1);
                    let _ = a.send(true);
                    b
                },
                q_tx2,
                Some(0),
                Duration::from_secs(10),
                || false,
                || Some(Some("usb:3:0".into())),
                Duration::from_millis(25),
            );
        });
        tx2.send(Msg::Warm(true)).unwrap();
        tx2.send(play()).unwrap();
        let end = Instant::now() + Duration::from_secs(2);
        while Instant::now() < end && !opened_usb.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(opened_usb.load(Ordering::SeqCst), "busy USB DAC fallback must retry and open usb:3:0 without a new hotplug event");
        assert_eq!(open_count.load(Ordering::SeqCst), 2, "must stop retrying once actual route matches desired usb:3:0");
        let (ack_tx, ack_rx) = sync_channel(1);
        tx2.send(Msg::CloseForSleep(ack_tx)).unwrap();
        let _ = ack_rx.recv_timeout(Duration::from_secs(2));
        drop(tx2);
        h2.join().unwrap();
    }

    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn ui_sound_restores_speaker_mixer_after_busy_usb_fallback_unplug_without_keypress() {
        use std::sync::atomic::AtomicUsize;
        struct FallbackSink {
            ring: crate::audio::Ring,
            actual: String,
        }
        impl MixerOutput for FallbackSink {
            fn ring(&self) -> Option<crate::audio::Ring> { Some(self.ring) }
            fn write(&mut self, _: &[i16]) -> bool {
                std::thread::sleep(Duration::from_millis(2));
                true
            }
            fn name(&self) -> &'static str { "mock-fallback" }
            fn latency_us(&mut self) -> u64 { 0 }
            fn opened_route(&self) -> Option<Option<String>> { Some(Some(self.actual.clone())) }
        }
        // Warm codec open + busy USB fallback (speaker mixer muted by `volume`) + USB unplugged
        // WITHOUT ANY KEY PRESS: mixer MUST still observe desired route `usb:3:0 -> codec`,
        // trigger speaker mixer restore, update `last_seen_route`, and reset `fallback_retries`!
        let desired_mode = Arc::new(AtomicUsize::new(0)); // 0=codec, 1=usb:3:0, 2=codec (unplugged), 3=usb:3:0 (replugged)
        let usb_busy = Arc::new(AtomicBool::new(true));
        let opens = Arc::new(AtomicUsize::new(0));
        let transitions: Arc<std::sync::Mutex<Vec<(Option<String>, Option<String>)>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let (dm_open, dm_route, ub_open, op, tr) = (
            desired_mode.clone(),
            desired_mode.clone(),
            usb_busy.clone(),
            opens.clone(),
            transitions.clone(),
        );
        let (tx3, rx3) = sync_channel(16);
        let (q_tx3, _q_rx3) = sync_channel(8);
        let h3 = std::thread::spawn(move || {
            mixer_with_route_hooks(
                rx3,
                move |ring| {
                    op.fetch_add(1, Ordering::SeqCst);
                    let actual = if dm_open.load(Ordering::SeqCst) == 3 && !ub_open.load(Ordering::SeqCst) {
                        "usb:3:0".to_string()
                    } else {
                        "codec".to_string()
                    };
                    Some(FallbackSink { ring, actual })
                },
                || {
                    let (a, b) = sync_channel(1);
                    let _ = a.send(true);
                    b
                },
                q_tx3,
                Some(0),
                Duration::from_secs(10),
                || false,
                move || {
                    let key = match dm_route.load(Ordering::SeqCst) {
                        1 | 3 => "usb:3:0",
                        _ => "codec",
                    };
                    Some(Some(key.into()))
                },
                Duration::from_millis(5),
                move |prev, next| {
                    tr.lock().unwrap().push((prev.clone().flatten(), next.clone().flatten()));
                },
                || true,
            );
        });
        // Warm up on codec.
        tx3.send(Msg::Warm(true)).unwrap();
        let end = Instant::now() + Duration::from_secs(2);
        while Instant::now() < end && opens.load(Ordering::SeqCst) < 1 {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(opens.load(Ordering::SeqCst) >= 1, "warm codec stream must open");

        // Plug busy USB DAC -> speaker mixer gets muted (`codec -> usb:3:0`), opens fall back to `codec`
        // until `fallback_retries` reaches `ROUTE_FALLBACK_MAX_RETRIES`.
        desired_mode.store(1, Ordering::SeqCst);
        let end = Instant::now() + Duration::from_secs(4);
        while Instant::now() < end && opens.load(Ordering::SeqCst) < (ROUTE_FALLBACK_MAX_RETRIES as usize + 1) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            transitions.lock().unwrap().iter().any(|(a, b)| a.as_deref() == Some("codec") && b.as_deref() == Some("usb:3:0")),
            "plugging busy USB must notify codec -> usb:3:0: {:?}",
            transitions.lock().unwrap()
        );

        // Unplug USB DAC WITHOUT any key press (`Msg::Play`)!
        // `opened_route` is ALREADY `codec`, while `last_seen_route` was `usb:3:0`:
        // idle route poll MUST still notify `usb:3:0 -> codec` (restoring speaker mixer) and reset retries!
        desired_mode.store(2, Ordering::SeqCst);
        let end = Instant::now() + Duration::from_secs(2);
        while Instant::now() < end
            && !transitions
                .lock()
                .unwrap()
                .iter()
                .any(|(a, b)| a.as_deref() == Some("usb:3:0") && b.as_deref() == Some("codec"))
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            transitions
                .lock()
                .unwrap()
                .iter()
                .any(|(a, b)| a.as_deref() == Some("usb:3:0") && b.as_deref() == Some("codec")),
            "unplugging busy USB over warm codec must restore speaker mixer without a key press: {:?}",
            transitions.lock().unwrap()
        );

        // Replug USB DAC (now free!) -> proves `last_seen_route` was updated to `codec` and `fallback_retries` reset!
        let opens_before_replug = opens.load(Ordering::SeqCst);
        usb_busy.store(false, Ordering::SeqCst);
        desired_mode.store(3, Ordering::SeqCst);
        let end = Instant::now() + Duration::from_secs(2);
        while Instant::now() < end && opens.load(Ordering::SeqCst) <= opens_before_replug {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            opens.load(Ordering::SeqCst) > opens_before_replug,
            "replugging USB after fallback unplug must reopen on usb:3:0 with fresh retry budget"
        );
        let (ack_tx, ack_rx) = sync_channel(1);
        tx3.send(Msg::CloseForSleep(ack_tx)).unwrap();
        let _ = ack_rx.recv_timeout(Duration::from_secs(2));
        drop(tx3);
        h3.join().unwrap();
    }

    /// A USB sound card connected while the menu's stream was closed: nobody had set its mixer up, so the first click was
    /// lost in the zeros it gets until then. The click now waits for the mixer and plays whole, once, on a card that only
    /// took the last one's place too; and back on the speaker, which the helper had switched off for the card.
    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn the_first_click_after_a_usb_card_came_or_went_unseen_is_heard_whole() {
        use crate::testutil::UsbCard;
        if std::env::var_os("POCKETUI_TEST_SOUND_HOST").is_none() {
            return crate::testutil::on_sound_hosts("ui_sound::tests::the_first_click_after_a_usb_card_came_or_went_unseen_is_heard_whole", &["baseos"]);
        }
        #[derive(Default)]
        struct Heard {
            /// Where the stream now open plays; None while closed.
            open: Option<String>,
            samples: Vec<i16>,
            too_early: bool,
        }
        struct Card(Arc<std::sync::Mutex<Heard>>, std::path::PathBuf);
        impl MixerOutput for Card {
            fn ring(&self) -> Option<crate::audio::Ring> { None }
            fn name(&self) -> &'static str { "recording test stream" }
            fn latency_us(&mut self) -> u64 { 0 }
            fn write(&mut self, samples: &[i16]) -> bool {
                std::thread::sleep(Duration::from_millis(2));
                let mut heard = self.0.lock().unwrap();
                if samples.iter().any(|s| *s != 0) {
                    let note = std::fs::read_to_string(self.1.join("run/usb-mixer")).ok();
                    let want = crate::baseos::usb_audio_card().map(|usb| format!("hw {}\n", usb.conn_key));
                    heard.too_early |= note != want;
                }
                if !heard.samples.is_empty() || samples.iter().any(|s| *s != 0) {
                    heard.samples.extend_from_slice(samples);
                }
                true
            }
        }
        impl Drop for Card {
            fn drop(&mut self) { self.0.lock().unwrap().open = None; }
        }
        let dir = std::path::PathBuf::from(std::env::var_os("POCKETUI_TEST_SOUND_DIR").unwrap());
        let heard = Arc::new(std::sync::Mutex::new(Heard::default()));
        let (tx, rx) = sync_channel(16);
        let (quantum, _quantum_rx) = sync_channel(32);
        let (h, d) = (heard.clone(), dir.clone());
        let check = MuteCheck { fresh: MUTE_FRESH, while_warm: mute_check_while_warm };
        let mixer = std::thread::spawn(move || {
            mixer_with(rx, move |_| {
                h.lock().unwrap().open = Some(crate::baseos::active_audio_target().route_key());
                Some(Card(h.clone(), d.clone()))
            }, check_audible, quantum, Some(0), check, || false);
        });
        // Three quick presses (one: a click), then nothing until the stream has closed: what was heard, and where.
        let press = |presses: usize| {
            *heard.lock().unwrap() = Heard::default();
            for _ in 0..presses {
                tx.send(Msg::Play(Sound::Nav, 1.0, false, Instant::now(), Duration::ZERO)).unwrap();
                std::thread::sleep(Duration::from_millis(40));
            }
        };
        let listen = || {
            let place = heard.lock().unwrap().open.clone();
            let end = Instant::now() + crate::testutil::timeout(KEEP_OPEN * 4);
            while heard.lock().unwrap().open.is_some() {
                assert!(Instant::now() < end, "the stream closes after the click");
                std::thread::sleep(Duration::from_millis(5));
            }
            let mut heard = heard.lock().unwrap();
            assert!(!heard.too_early, "{place:?}: sound before the mixer was set up");
            let end = heard.samples.iter().rposition(|s| *s != 0).map_or(0, |i| i + 1);
            heard.samples.truncate(end);
            let start = heard.samples.iter().position(|s| *s != 0).unwrap_or(0) / 2 * 2;
            (place.unwrap_or_default(), heard.samples[start..].to_vec())
        };
        let click = |presses: usize| {
            press(presses);
            listen()
        };
        let (place, whole) = click(1);
        assert_eq!(place, "codec");
        assert!(whole.len() > CHUNK_FRAMES, "a click on the speaker: {} samples", whole.len());
        // The helper takes a while on the card's mixer, as on the handheld.
        std::fs::write(dir.join("amixer-slow"), "0.4").unwrap();
        for usbid in ["0bda:4b11", "1395:0025"] {
            let _card = UsbCard::connect(&dir, usbid);
            let (place, samples) = click(3);
            assert_eq!(place, "usb:3:0", "{usbid}");
            assert!(samples == whole, "{usbid}: {} of {} samples of the first click", samples.len(), whole.len());
            let (_, again) = click(1);
            assert!(again == whole, "{usbid}: and the next one");
            // Taken out (or changed for the next card) while the stream is closed.
        }
        // A helper that fails on a card is left alone after three runs, but no click goes into the zeros for it. The next
        // one waits as well, and is heard whole when the card is set up after all (a volume key runs the helper too).
        {
            let runs = || std::fs::read_to_string(dir.join("volume.log")).unwrap().lines().count();
            let before = runs();
            std::fs::remove_file(dir.join("amixer-slow")).unwrap();
            std::fs::write(dir.join("volume-broken"), "").unwrap();
            let _card = UsbCard::connect(&dir, "0d8c:0014");
            assert_eq!(click(1), ("usb:3:0".into(), Vec::new()), "nothing to hear on a card nobody could set up");
            assert_eq!(runs() - before, 3, "runs of the failing helper");
            press(1);
            std::thread::sleep(Duration::from_millis(300));
            std::fs::remove_file(dir.join("volume-broken")).unwrap();
            assert!(std::process::Command::new(dir.join("bin/volume")).arg("restore").status().unwrap().success());
            let (_, samples) = listen();
            assert!(samples == whole, "set up while the click waited: {} of {} samples", samples.len(), whole.len());
            assert_eq!(runs() - before, 4, "the mixer didn't start the helper again");
        }
        let (place, samples) = click(1);
        assert_eq!(place, "codec");
        assert!(samples == whole, "back on the speaker: {} of {} samples", samples.len(), whole.len());
        // Muted: a new card stays silent.
        let _card = UsbCard::connect(&dir, "0bda:4b11");
        std::fs::write(dir.join("state/baseos-muted"), "1\n").unwrap();
        std::thread::sleep(MUTE_FRESH);
        assert_eq!(click(1).1, Vec::<i16>::new(), "muted");
        assert_eq!(std::fs::read_to_string(dir.join("pactl.log")).unwrap(), "", "no program is asked for any of it");
        drop(tx);
        mixer.join().unwrap();
    }

    /// A click whose card took too long to be set up was let go into it all the same: out of place, and without its start
    /// when the card came right then. It is dropped now, each press has its own time, and the next one is heard whole.
    #[test]
    fn a_click_that_waited_too_long_for_its_card_is_dropped_and_the_next_one_plays() {
        #[derive(Default)]
        struct Heard {
            samples: Vec<i16>,
            silent_writes: usize,
        }
        struct Card(Arc<std::sync::Mutex<Heard>>);
        impl MixerOutput for Card {
            fn ring(&self) -> Option<crate::audio::Ring> { None }
            fn name(&self) -> &'static str { "recording test stream" }
            fn latency_us(&mut self) -> u64 { 0 }
            fn write(&mut self, samples: &[i16]) -> bool {
                std::thread::sleep(Duration::from_millis(1));
                let mut heard = self.0.lock().unwrap();
                let silent = samples.iter().all(|s| *s == 0);
                heard.silent_writes = if silent { heard.silent_writes + 1 } else { 0 };
                if !silent || !heard.samples.is_empty() {
                    heard.samples.extend_from_slice(samples);
                }
                true
            }
        }
        let heard = Arc::new(std::sync::Mutex::new(Heard::default()));
        let set_up = Arc::new(AtomicBool::new(true));
        let (tx, rx) = sync_channel(16);
        let (quantum, _quantum_rx) = sync_channel(32);
        let (h, s) = (heard.clone(), set_up.clone());
        let mixer = std::thread::spawn(move || {
            mixer_with_route_hooks(
                rx,
                move |_| Some(Card(h.clone())),
                || { let (a, b) = sync_channel(1); a.send(true).unwrap(); b },
                quantum,
                Some(0),
                Duration::from_secs(60),
                || false,
                || None,
                ROUTE_FALLBACK_RETRY_WAIT,
                |_, _| {},
                move || s.load(Ordering::SeqCst),
            );
        });
        let press = |sound| tx.send(Msg::Play(sound, 1.0, false, Instant::now(), Duration::ZERO)).unwrap();
        // What comes out until it is quiet again, from the first sample to the last.
        let listen = |what: &str| {
            let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(3));
            loop {
                let mut heard = heard.lock().unwrap();
                if !heard.samples.is_empty() && heard.silent_writes > 50 {
                    let mut samples = std::mem::take(&mut heard.samples);
                    samples.truncate(samples.iter().rposition(|s| *s != 0).map_or(0, |i| i + 1));
                    return samples;
                }
                drop(heard);
                assert!(Instant::now() < end, "{what}: nothing to hear");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        press(Sound::Nav);
        let nav = listen("a click");
        press(Sound::Confirm);
        let confirm = listen("another");
        assert!(nav != confirm && nav.len() > CHUNK_FRAMES, "{} and {} samples", nav.len(), confirm.len());
        // Two presses at a card not set up yet; it comes when the first one's time is over and the second one's isn't.
        set_up.store(false, Ordering::SeqCst);
        press(Sound::Nav);
        std::thread::sleep(SETTLE_WAIT - Duration::from_millis(300));
        press(Sound::Confirm);
        std::thread::sleep(Duration::from_millis(800));
        assert_eq!(heard.lock().unwrap().samples.len(), 0, "sound on a card that isn't set up");
        set_up.store(true, Ordering::SeqCst);
        assert!(listen("the second press") == confirm, "only the second press, and whole");
        // Too late for the only press there was: nothing comes out later. The next one is heard as ever.
        set_up.store(false, Ordering::SeqCst);
        press(Sound::Nav);
        std::thread::sleep(SETTLE_WAIT + Duration::from_millis(300));
        set_up.store(true, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(heard.lock().unwrap().samples.len(), 0, "a click long after its press");
        press(Sound::Nav);
        assert!(listen("the next press") == nav, "the next press, whole");
        drop(tx);
        mixer.join().unwrap();
    }

    /// A USB sound card another program holds: the backend plays on the chip instead, but the lease went by the card, and
    /// the chip's amplifier stayed powered for the rest of the minute. It rests as soon as without a card. The route is
    /// still followed without a press, and a card that does play keeps its stream warm.
    #[test]
    fn the_chip_rests_too_when_a_warm_stream_ends_up_on_it() {
        use std::sync::Mutex;
        struct Card(Arc<Mutex<Option<String>>>, String);
        impl MixerOutput for Card {
            fn ring(&self) -> Option<crate::audio::Ring> { None }
            fn name(&self) -> &'static str { "test stream" }
            fn latency_us(&mut self) -> u64 { 0 }
            fn write(&mut self, _: &[i16]) -> bool { std::thread::sleep(Duration::from_millis(2)); true }
            fn opened_route(&self) -> Option<Option<String>> { Some(Some(self.1.clone())) }
        }
        impl Drop for Card {
            fn drop(&mut self) { *self.0.lock().unwrap() = None; }
        }
        let open = Arc::new(Mutex::new(None::<String>));
        let opens = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let wanted = Arc::new(Mutex::new("usb:3:0".to_string()));
        let busy = Arc::new(AtomicBool::new(true));
        let changes = Arc::new(Mutex::new(Vec::<String>::new()));
        let (tx, rx) = sync_channel(16);
        let (quantum, _quantum_rx) = sync_channel(32);
        let (o, n, w, b, w2, c) = (open.clone(), opens.clone(), wanted.clone(), busy.clone(), wanted.clone(), changes.clone());
        let mixer = std::thread::spawn(move || {
            mixer_with_route_hooks(
                rx,
                move |_| {
                    let wanted = w.lock().unwrap().clone();
                    let actual = if b.load(Ordering::SeqCst) { "codec".into() } else { wanted };
                    n.fetch_add(1, Ordering::SeqCst);
                    *o.lock().unwrap() = Some(actual.clone());
                    Some(Card(o.clone(), actual))
                },
                || { let (a, b) = sync_channel(1); a.send(true).unwrap(); b },
                quantum,
                Some(0),
                MUTE_FRESH,
                || false,
                move || Some(Some(w2.lock().unwrap().clone())),
                ROUTE_FALLBACK_RETRY_WAIT,
                move |_, to| c.lock().unwrap().push(to.clone().flatten().unwrap()),
                || true,
            );
        });
        let now_open = || open.lock().unwrap().clone();
        let wait = |what: &str, time: Duration, done: &dyn Fn() -> bool| {
            let end = Instant::now() + crate::testutil::timeout(time);
            while !done() {
                assert!(Instant::now() < end, "{what}: open on {:?}", now_open());
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        // What the event loop sends for a press; its lease goes by the USB card and holds all through this test.
        let pressed = Instant::now();
        tx.send(Msg::Warm(true)).unwrap();
        tx.send(Msg::Play(Sound::Nav, 1.0, false, Instant::now(), Duration::ZERO)).unwrap();
        wait("the busy card's sound goes to the chip", Duration::from_secs(1), &|| now_open().as_deref() == Some("codec"));
        wait("the chip rests soon after the last sound", KEEP_OPEN * 2, &|| now_open().is_none() && pressed.elapsed() > KEEP_OPEN);
        let count = opens.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(1800));
        assert_eq!((now_open(), opens.load(Ordering::SeqCst)), (None, count), "nothing but a sound opens it again");
        // Unplugged and, free now, plugged in again: both seen without a press.
        *wanted.lock().unwrap() = "codec".into();
        wait("the speaker's mixer is asked for", Duration::from_secs(1), &|| changes.lock().unwrap().last().is_some_and(|c| c == "codec"));
        assert_eq!(now_open(), None, "the chip goes on resting");
        busy.store(false, Ordering::SeqCst);
        *wanted.lock().unwrap() = "usb:3:0".into();
        wait("the free card's stream opens warm", Duration::from_secs(1), &|| now_open().as_deref() == Some("usb:3:0"));
        let count = opens.load(Ordering::SeqCst);
        std::thread::sleep(KEEP_OPEN + Duration::from_millis(700));
        assert_eq!((now_open().as_deref(), opens.load(Ordering::SeqCst)), (Some("usb:3:0"), count), "a card that plays stays warm");
        // Headphones out after a while without a sound: the chip isn't opened for nothing.
        *wanted.lock().unwrap() = "codec".into();
        wait("the card's stream closes", Duration::from_secs(1), &|| now_open().is_none());
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!((now_open(), opens.load(Ordering::SeqCst)), (None, count));
        assert!(warm_until_for(pressed, Instant::now(), || false).is_some(), "the event loop's lease held all along");
        // The next sound is heard as ever.
        tx.send(Msg::Play(Sound::Nav, 1.0, false, Instant::now(), Duration::ZERO)).unwrap();
        wait("a press opens the chip", Duration::from_secs(1), &|| now_open().as_deref() == Some("codec"));
        tx.send(Msg::Stop(false)).unwrap();
        drop(tx);
        mixer.join().unwrap();
    }

    #[test]
    fn a_voice_asked_to_wait_starts_that_many_frames_later_and_then_plays_whole() {
        let bank = vec![vec![500i16; 100]];
        let mut voices = vec![Voice { sound: 0, pos: 0, gain: 1.0, wait: CHUNK_FRAMES + 10 }];
        let mut chunk = vec![0i16; CHUNK_FRAMES * 2];
        mix(&mut chunk, &mut voices, &bank);
        assert!(chunk.iter().all(|s| *s == 0), "still waiting");
        assert_eq!(voices.len(), 1, "a waiting voice is kept");
        mix(&mut chunk, &mut voices, &bank);
        assert_eq!((chunk[9 * 2], chunk[10 * 2], chunk[109 * 2], chunk[110 * 2]), (0, 500, 500, 0), "frames 10 to 109");
        assert!(voices.is_empty());
    }

    #[test]
    fn every_case_has_an_opening_and_every_game_a_way_in() {
        use crate::media::Medium as M;
        assert_eq!(opening(M::Snes), Sound::BoxOpen, "the cartridge systems' cardboard box");
        assert_eq!(opening(M::Gba), Sound::BoxOpen);
        for m in [M::MegaDrive, M::Umd, M::Ds] {
            assert_eq!(opening(m), Sound::CaseOpen, "{m:?}: plastic");
        }
        assert_eq!((opening(M::Ps1), closing(M::Ps1)), (Sound::JewelOpen, Sound::JewelShut));
        assert_eq!((opening(M::Ps2), closing(M::Ps2)), (Sound::DvdOpen, Sound::DvdShut));
        assert_eq!(going_in(Game::of("n64", "game.rom"), FormFactor::of("n64")), Sound::CartIn);
        assert_eq!(going_in(Game::of("megadrive", "game.rom"), FormFactor::of("megadrive")), Sound::CartIn, "a cartridge in a plastic case");
        assert_eq!(going_in(Game::of("gamecube", "game.rom"), FormFactor::of("gamecube")), Sound::DiscIn);
        assert_eq!(going_in(Game::of("psp", "game.rom"), FormFactor::of("psp")), Sound::DiscIn);
        assert_eq!(going_in(Game::of("psvita", "game.rom"), FormFactor::of("psvita")), Sound::CardIn);
        // Old computers' floppy disks and tapes, each into its drive or deck (0.9).
        for (system, sound) in [("pc", Sound::FloppyIn), ("amiga", Sound::FloppyIn), ("atarist", Sound::FloppyIn), ("c64", Sound::Floppy525In), ("apple2", Sound::Floppy525In), ("pc-9800", Sound::Floppy525In), ("zxspectrum", Sound::TapeIn)] {
            assert_eq!(going_in(Game::of(system, "game.zip"), FormFactor::of(system)), sound, "{system}");
        }
    }

    #[test]
    fn every_embedded_sound_has_a_playback_route() {
        // The menu, photo, CRT and wrap are triggered directly by their own flows.
        let mut played = vec![Sound::Nav, Sound::Confirm, Sound::Back, Sound::Menu, Sound::Switcher, Sound::Error,
            Sound::Volume, Sound::Shutter, Sound::CrtOn, Sound::TvStatic, Sound::WrapTear];
        for system in ["nes", "snes", "gba", "nds", "psx", "ps2", "psp", "wii", "pc", "c64", "zxspectrum"] {
            let medium = crate::media::Medium::of(system);
            let game = Game::of(system, "game.rom");
            let form = FormFactor::of(system);
            let mechanism = crate::insert_rig::moving_kind(system, game);
            for cozy in [false, true] {
                played.extend(crate::insert_scene::cues(cozy, medium, game, form, mechanism, true).into_iter().map(|cue| cue.sound));
            }
            let way = crate::eject::Way::new(crate::eject::Screen::of(form), true, mechanism.is_some());
            played.extend(way.sounds(medium, game, form, mechanism).into_iter().map(|(sound, _)| sound));
            if crate::insert_scene::power_on_light(system, true, true, true).is_some() {
                played.push(crate::insert_scene::switch_on_cue(system, game).sound);
            }
        }
        let missing: Vec<_> = ALL.iter().filter(|sound| !played.contains(sound)).collect();
        assert!(missing.is_empty(), "embedded sounds without a route: {missing:?}");
    }

    /// The launch queues the sound `hit_at` before the moment the animation shows: the loudest moment of the file is
    /// right there (the click), not before it (the slide) or long after.
    #[test]
    fn the_hit_is_where_hit_at_says() {
        for s in [Sound::CartIn, Sound::DiscIn, Sound::DiscDrop, Sound::DiscShut, Sound::CardIn, Sound::Insert, Sound::WrapTear,
            Sound::NesSlide, Sound::NesPress, Sound::NesDoorShut, Sound::TrayOpen, Sound::TrayShut,
            Sound::JewelOpen, Sound::JewelShut, Sound::DvdOpen, Sound::DvdShut, Sound::FloppyIn, Sound::Floppy525In, Sound::TapeIn] {
            let pcm = synth(s);
            let loudest = pcm.iter().enumerate().max_by_key(|(_, v)| v.unsigned_abs()).unwrap().0;
            let ms = loudest as f32 * 1000.0 / RATE as f32;
            let hit = hit_at(s).as_millis() as f32;
            assert!(ms >= hit && ms < hit + 12.0, "{s:?}: loudest at {ms:.1} ms, hit_at {hit} ms");
        }
    }

    #[test]
    fn a_skip_drops_the_sounds_still_waiting_and_lets_a_started_one_finish() {
        let bank = vec![vec![1000i16; 480]];
        let mut voices = vec![Voice { sound: 0, pos: 100, gain: 1.0, wait: 0 }, Voice { sound: 0, pos: 100, gain: 1.0, wait: 4800 }, Voice { sound: 0, pos: 0, gain: 1.0, wait: 1 }];
        forget_unstarted(&mut voices);
        assert_eq!(voices.len(), 1);
        assert_eq!(voices[0].wait, 0);
        // Long after, nothing comes of the ones dropped.
        let mut chunk = vec![0i16; 2 * 2000];
        mix(&mut chunk, &mut voices, &bank);
        assert!(voices.is_empty(), "the started one ended");
        assert!(chunk[2 * 1000..].iter().all(|v| *v == 0));
    }

    #[test]
    fn the_quick_click_is_quieter_and_a_wait_is_bounded() {
        assert!(10f32.powf(QUICK_DB / 20.0) < 0.6);
        assert!(MAX_AFTER >= Duration::from_secs(2) && MAX_AFTER <= Duration::from_secs(5));
    }

    #[test]
    fn a_sound_played_by_hand_keeps_the_generic_one_out_once() {
        played();
        assert!(take_played());
        assert!(!take_played());
    }

    #[test]
    fn refusals_are_taken_once() {
        refuse();
        assert!(take_refused());
        assert!(!take_refused());
    }

    /// A game starts while the mixer's queue is full (its output stuck in a slow write): the stop is not lost, the output
    /// closes ahead of the queued sounds, and none of them opens it again. On BaseOS that stream would hold the chip and
    /// the game would start without sound. Red before: `try_send` dropped the stop and the warm stream stayed open.
    #[test]
    fn a_stop_behind_a_full_queue_still_closes_the_output() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::{Arc, Condvar, Mutex};
        static SLOT: CloseFirst = CloseFirst::new();
        struct Gated {
            active: Arc<AtomicUsize>,
            blocked: Arc<AtomicUsize>,
            gate: Arc<(Mutex<bool>, Condvar)>,
        }
        impl MixerOutput for Gated {
            fn ring(&self) -> Option<crate::audio::Ring> { None }
            fn write(&mut self, _: &[i16]) -> bool {
                let (lock, cv) = &*self.gate;
                let mut shut = lock.lock().unwrap();
                if *shut {
                    self.blocked.fetch_add(1, Ordering::SeqCst);
                }
                while *shut {
                    shut = cv.wait(shut).unwrap();
                }
                std::thread::sleep(Duration::from_millis(1));
                true
            }
            fn name(&self) -> &'static str { "gated" }
            fn latency_us(&mut self) -> u64 { 0 }
        }
        impl Drop for Gated {
            fn drop(&mut self) { self.active.fetch_sub(1, Ordering::SeqCst); }
        }
        let active = Arc::new(AtomicUsize::new(0));
        let blocked = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let (a2, b2, g2) = (active.clone(), blocked.clone(), gate.clone());
        let (tx, rx) = sync_channel(16);
        let (q_tx, _q_rx) = sync_channel(64);
        let h = std::thread::spawn(move || {
            struct ResetChanging;
            impl Drop for ResetChanging {
                fn drop(&mut self) { CHANGING.store(false, Ordering::Relaxed); }
            }
            let _reset = ResetChanging;
            CLOSE_SLOT.with(|s| s.set(Some(&SLOT)));
            mixer_with(
                rx,
                move |_| {
                    a2.fetch_add(1, Ordering::SeqCst);
                    Some(Gated { active: a2.clone(), blocked: b2.clone(), gate: g2.clone() })
                },
                || {
                    let (atx, arx) = sync_channel(1);
                    let _ = atx.send(true);
                    arx
                },
                q_tx,
                Some(0),
                Duration::from_secs(60),
                || false,
            );
        });
        let wait = |what: &str, ok: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(3);
            while !ok() {
                assert!(Instant::now() < deadline, "{what}");
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        tx.send(Msg::Warm(true)).unwrap();
        tx.send(Msg::Play(Sound::Confirm, 0.5, false, Instant::now(), Duration::ZERO)).unwrap();
        wait("the warm stream opened", &|| active.load(Ordering::SeqCst) == 1);
        *gate.0.lock().unwrap() = true;
        tx.send(Msg::Play(Sound::Confirm, 0.5, false, Instant::now(), Duration::ZERO)).unwrap();
        wait("the output stuck in a write", &|| blocked.load(Ordering::SeqCst) > 0);
        while tx.try_send(Msg::Play(Sound::Confirm, 0.5, false, Instant::now(), Duration::ZERO)).is_ok() {}
        stop_on(&tx, &SLOT, false);
        *gate.0.lock().unwrap() = false;
        gate.1.notify_all();
        wait("the output closed for the game", &|| active.load(Ordering::SeqCst) == 0);
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(active.load(Ordering::SeqCst), 0, "a sound queued before the stop opened the output again");
        drop(tx);
        h.join().unwrap();
    }

    /// BaseOS, the Brick and dArkOS have no PipeWire (`native_alsa_host`): the shelf never asks for a quantum, so no
    /// `pw-metadata` runs and no sound waits for a change that cannot come. Red before: only the RG556 was fixed, and every
    /// change on BaseOS waited for an answer that never came.
    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn a_host_without_pipewire_never_changes_the_quantum() {
        const CHILD: &str = "POCKETUI_TEST_UI_SOUND_NATIVE";
        if std::env::var_os(CHILD).is_some() {
            assert!(fixed_quantum());
            assert_eq!(shelf_quantum(false, configured_shelf_quantum(fixed_quantum(), Some(256))), None);
            return;
        }
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["ui_sound::tests::a_host_without_pipewire_never_changes_the_quantum", "--exact"])
            .env(CHILD, "1")
            .env("POCKETUI_HOST", "baseos")
            .env("POCKETUI_DEVICE", "rg35xx-plus")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    fn fixed_quantum_overrides_env_for_shelf() {
        assert_eq!(configured_shelf_quantum(true, None), Some(0));
        assert_eq!(configured_shelf_quantum(true, Some(256)), Some(0));
        assert_eq!(shelf_quantum(false, configured_shelf_quantum(true, Some(256))), None);
        assert_eq!(configured_shelf_quantum(false, Some(256)), Some(256));
        assert_eq!(configured_shelf_quantum(false, None), None);
    }

    #[test]
    fn mixer_skips_initial_shelf_quantum_when_stopped_before_start() {
        struct NoSink;
        impl MixerOutput for NoSink {
            fn ring(&self) -> Option<crate::audio::Ring> { None }
            fn write(&mut self, _: &[i16]) -> bool { true }
            fn name(&self) -> &'static str { "none" }
            fn latency_us(&mut self) -> u64 { 0 }
        }
        let (tx, rx) = sync_channel(4);
        let (q_tx, q_rx) = sync_channel(4);
        let h = std::thread::spawn(move || {
            mixer_with(rx, |_| Option::<NoSink>::None, || {
                let (a, b) = sync_channel(1);
                let _ = a.send(false);
                b
            }, q_tx, Some(256), Duration::from_millis(20), || false);
        });
        drop(tx);
        h.join().unwrap();
        assert!(q_rx.try_recv().is_err(), "deferred mixer must not request Q::Shelf when stop_for ran first");
    }

    #[test]
    fn close_for_sleep_confirms_only_after_the_pcm_handle_is_dropped() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::{Condvar, Mutex};
        static SLOT: CloseFirst = CloseFirst::new();
        struct SlowDropSink {
            active: Arc<AtomicUsize>,
            closed: Arc<AtomicUsize>,
            drop_entered: Arc<AtomicBool>,
            gate: Arc<(Mutex<bool>, Condvar)>,
        }
        impl MixerOutput for SlowDropSink {
            fn ring(&self) -> Option<crate::audio::Ring> { None }
            fn write(&mut self, _: &[i16]) -> bool {
                std::thread::sleep(Duration::from_millis(2));
                true
            }
            fn name(&self) -> &'static str { "slow-drop" }
            fn latency_us(&mut self) -> u64 { 0 }
        }
        impl Drop for SlowDropSink {
            fn drop(&mut self) {
                self.drop_entered.store(true, Ordering::SeqCst);
                let (lock, cv) = &*self.gate;
                let mut released = lock.lock().unwrap();
                while !*released {
                    released = cv.wait(released).unwrap();
                }
                self.active.fetch_sub(1, Ordering::SeqCst);
                self.closed.fetch_add(1, Ordering::SeqCst);
            }
        }

        assert_eq!(sleep_close_timeout(false), Duration::from_millis(250));
        assert_eq!(sleep_close_timeout(true), Duration::from_millis(1000));

        let opens = Arc::new(AtomicUsize::new(0));
        let active = Arc::new(AtomicUsize::new(0));
        let closed = Arc::new(AtomicUsize::new(0));
        let drop_entered = Arc::new(AtomicBool::new(false));
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let (o2, a2, c2, d2, g2) = (opens.clone(), active.clone(), closed.clone(), drop_entered.clone(), gate.clone());
        let (tx, rx) = sync_channel(16);
        let (q_tx, _q_rx) = sync_channel(16);
        let h = std::thread::spawn(move || {
            struct ResetChanging;
            impl Drop for ResetChanging {
                fn drop(&mut self) {
                    CHANGING.store(false, Ordering::Relaxed);
                }
            }
            let _reset = ResetChanging;
            CLOSE_SLOT.with(|s| s.set(Some(&SLOT)));
            mixer_with(
                rx,
                move |_| {
                    o2.fetch_add(1, Ordering::SeqCst);
                    a2.fetch_add(1, Ordering::SeqCst);
                    Some(SlowDropSink {
                        active: a2.clone(),
                        closed: c2.clone(),
                        drop_entered: d2.clone(),
                        gate: g2.clone(),
                    })
                },
                || {
                    let (atx, arx) = sync_channel(1);
                    let _ = atx.send(true);
                    arx
                },
                q_tx,
                Some(0),
                Duration::from_secs(60),
                || false,
            );
        });

        tx.send(Msg::Warm(true)).unwrap();
        tx.send(Msg::Play(Sound::Confirm, 0.5, false, Instant::now(), Duration::ZERO)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while active.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(active.load(Ordering::SeqCst), 1);

        // Queue another play ahead of the close: close_for_sleep must cut ahead and drop the active stream right away.
        tx.send(Msg::Play(Sound::Nav, 0.5, false, Instant::now(), Duration::ZERO)).unwrap();
        let (done_tx, done_rx) = sync_channel(1);
        let tx_call = tx.clone();
        let caller = std::thread::spawn(move || {
            let _ = done_tx.send(close_for_sleep_with(&tx_call, &SLOT, Duration::from_millis(1000)));
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        while !drop_entered.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(drop_entered.load(Ordering::SeqCst), "Drop must start promptly without waiting for a long cue");

        // While Drop is still blocked, close_for_sleep must not confirm closure early.
        assert!(!close_for_sleep_with(&tx, &SLOT, Duration::from_millis(30)), "must return false on timeout while handle is open");
        assert!(done_rx.try_recv().is_err(), "waiting caller must remain blocked until Drop finishes");
        assert_eq!(active.load(Ordering::SeqCst), 1);

        // Releasing Drop unblocks the caller with true only after active drops to 0, without opening the queued play.
        *gate.0.lock().unwrap() = true;
        gate.1.notify_all();
        assert!(done_rx.recv_timeout(Duration::from_secs(2)).expect("caller finished"), "must return true after Drop completes");
        caller.join().unwrap();
        assert_eq!(active.load(Ordering::SeqCst), 0);
        assert_eq!(closed.load(Ordering::SeqCst), 1);
        assert_eq!(opens.load(Ordering::SeqCst), 1);

        drop(tx);
        h.join().unwrap();
        assert!(SLOT.take().is_none(), "no stale close request may remain after mixer drains and exits");
    }

    #[test]
    fn close_for_sleep_drops_active_and_warm_stream_synchronously_before_returning() {
        use std::sync::atomic::AtomicUsize;
        struct TrackedSink {
            ring: crate::audio::Ring,
            active: Arc<AtomicUsize>,
            closed: Arc<AtomicUsize>,
        }
        impl MixerOutput for TrackedSink {
            fn ring(&self) -> Option<crate::audio::Ring> { Some(self.ring) }
            fn write(&mut self, _: &[i16]) -> bool {
                std::thread::sleep(Duration::from_millis(2));
                true
            }
            fn name(&self) -> &'static str { "tracked" }
            fn latency_us(&mut self) -> u64 { 0 }
        }
        impl Drop for TrackedSink {
            fn drop(&mut self) {
                self.active.fetch_sub(1, Ordering::SeqCst);
                self.closed.fetch_add(1, Ordering::SeqCst);
            }
        }
        static SLOT: CloseFirst = CloseFirst::new();
        let active = Arc::new(AtomicUsize::new(0));
        let closed = Arc::new(AtomicUsize::new(0));
        let (a2, c2) = (active.clone(), closed.clone());
        let (tx, rx) = sync_channel(16);
        let (q_tx, _q_rx) = sync_channel(8);
        let h = std::thread::spawn(move || {
            CLOSE_SLOT.with(|s| s.set(Some(&SLOT)));
            // This mixer has no quantum worker. Disable requests as in Rig and clear any
            // pending change on exit, including if the mixer unwinds.
            struct ResetChanging;
            impl Drop for ResetChanging {
                fn drop(&mut self) {
                    CHANGING.store(false, Ordering::Relaxed);
                }
            }
            let _reset = ResetChanging;
            mixer_with(
                rx,
                move |ring| {
                    a2.fetch_add(1, Ordering::SeqCst);
                    Some(TrackedSink { ring, active: a2.clone(), closed: c2.clone() })
                },
                || {
                    let (atx, arx) = sync_channel(1);
                    let _ = atx.send(true);
                    arx
                },
                q_tx,
                Some(0),
                Duration::from_secs(60),
                || false,
            );
        });
        // Open warm stream and play a sound (well within KEEP_OPEN = 2 s).
        tx.send(Msg::Warm(true)).unwrap();
        tx.send(Msg::Play(Sound::Confirm, 0.5, false, Instant::now(), Duration::ZERO)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while active.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(active.load(Ordering::SeqCst), 1, "UI sound stream is open before sleep");
        // Suspend must close the stream synchronously before returning, even while warm and within KEEP_OPEN.
        assert!(close_for_sleep_with(&tx, &SLOT, Duration::from_millis(250)), "close_for_sleep must acknowledge");
        assert_eq!(active.load(Ordering::SeqCst), 0, "ALSA/PipeWire stream must already be closed when close_for_sleep returns");
        assert_eq!(closed.load(Ordering::SeqCst), 1);
        drop(tx);
        h.join().unwrap();
    }

    /// What `release_chip_for_game` sends, on a stream kept warm and on one opened for a press: the stream is closed when
    /// the call returns, well inside `KEEP_OPEN`, and a sound still waiting for its moment doesn't open it again.
    #[test]
    fn a_released_chip_is_free_at_once_and_stays_free_warm_or_cold() {
        static SLOT: CloseFirst = CloseFirst::new();
        for warm in [true, false] {
            let rig = Rig::start_with(true, Some(&SLOT));
            if warm {
                rig.tx.send(Msg::Warm(true)).unwrap();
            }
            rig.press();
            let t = Instant::now();
            while rig.loud_writes.load(Ordering::SeqCst) == 0 && t.elapsed() < crate::testutil::timeout(Duration::from_secs(2)) {
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!((rig.opens(), rig.open_now()), (1, 1), "warm {warm}: open for the press");
            rig.tx.send(Msg::Play(Sound::Confirm, 0.5, false, Instant::now(), Duration::from_millis(80))).unwrap();
            let t = Instant::now();
            rig.tx.send(Msg::ForgetWaiting).unwrap();
            assert!(close_for_sleep_with(&rig.tx, &SLOT, crate::testutil::timeout(Duration::from_millis(250))), "warm {warm}: answered");
            assert_eq!(rig.open_now(), 0, "warm {warm}: closed when the call returns");
            assert!(t.elapsed() < KEEP_OPEN / 2, "warm {warm}: never waits KEEP_OPEN, took {:?}", t.elapsed());
            std::thread::sleep(Duration::from_millis(200));
            assert_eq!((rig.opens(), rig.open_now()), (1, 0), "warm {warm}: nothing opens the chip again");
            rig.finish();
        }
    }

    #[test]
    fn recheck_invalidates_audible_cache_immediately_and_releases_shelf_quantum_on_mute() {
        use std::sync::atomic::AtomicUsize;
        struct TrackedSink(Arc<AtomicUsize>);
        impl MixerOutput for TrackedSink {
            fn ring(&self) -> Option<crate::audio::Ring> { None }
            fn write(&mut self, _: &[i16]) -> bool {
                std::thread::sleep(Duration::from_millis(1));
                true
            }
            fn name(&self) -> &'static str { "tracked" }
            fn latency_us(&mut self) -> u64 { 0 }
        }
        impl Drop for TrackedSink {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        struct ResetChanging;
        impl Drop for ResetChanging {
            fn drop(&mut self) {
                CHANGING.store(false, Ordering::Relaxed);
            }
        }
        let wait_for = |pred: &dyn Fn() -> bool| {
            let deadline = Instant::now() + crate::testutil::timeout(Duration::from_secs(2));
            while !pred() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(2));
            }
            assert!(pred());
        };
        // Part 1: open warm stream on the shelf with a long mute_fresh (60 s). Dropping to zero volume and sending
        // Msg::Recheck closes the stream immediately and returns PipeWire's quantum with Q::Leave(true).
        let audible = Arc::new(AtomicBool::new(true));
        let active = Arc::new(AtomicUsize::new(0));
        let opens = Arc::new(AtomicUsize::new(0));
        let (a2, o2, ask) = (active.clone(), opens.clone(), audible.clone());
        let (tx, rx) = sync_channel(16);
        let (q_tx, q_rx) = sync_channel(16);
        let h = std::thread::spawn(move || {
            let _reset = ResetChanging;
            mixer_with(
                rx,
                move |_| {
                    a2.fetch_add(1, Ordering::SeqCst);
                    o2.fetch_add(1, Ordering::SeqCst);
                    Some(TrackedSink(a2.clone()))
                },
                move || {
                    let (atx, arx) = sync_channel(1);
                    let _ = atx.send(ask.load(Ordering::SeqCst));
                    arx
                },
                q_tx,
                Some(256),
                Duration::from_secs(60),
                || true,
            );
        });
        assert_eq!(q_rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(2))), Ok(Q::Shelf(256)));
        CHANGING.store(false, Ordering::Relaxed);
        tx.send(Msg::Warm(true)).unwrap();
        wait_for(&|| active.load(Ordering::SeqCst) == 1);
        audible.store(false, Ordering::SeqCst);
        tx.send(Msg::Recheck).unwrap();
        wait_for(&|| active.load(Ordering::SeqCst) == 0);
        assert_eq!(
            q_rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(2))),
            Ok(Q::Leave(true)),
            "closing on mute must release PipeWire's shelf quantum"
        );
        CHANGING.store(false, Ordering::Relaxed);
        // Unmuting again reopens the warm stream and reclaims the shelf quantum.
        audible.store(true, Ordering::SeqCst);
        tx.send(Msg::Recheck).unwrap();
        wait_for(&|| active.load(Ordering::SeqCst) == 1);
        assert_eq!(
            q_rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(2))),
            Ok(Q::Shelf(256)),
            "unmuting must reclaim the shelf quantum"
        );
        CHANGING.store(false, Ordering::Relaxed);
        // Part 2: closed stream with a fresh audible cache (60 s). After Msg::Recheck at zero volume, an immediate
        // D-pad press must not reuse the stale audible cache to open a stream.
        tx.send(Msg::Warm(false)).unwrap();
        tx.send(Msg::Stop(true)).unwrap();
        wait_for(&|| active.load(Ordering::SeqCst) == 0);
        let opens_before = opens.load(Ordering::SeqCst);
        audible.store(false, Ordering::SeqCst);
        tx.send(Msg::Recheck).unwrap();
        tx.send(Msg::Play(Sound::Nav, 1.0, false, Instant::now(), Duration::ZERO)).unwrap();
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(opens.load(Ordering::SeqCst), opens_before, "recheck must invalidate the audible cache before Play");
        assert_eq!(active.load(Ordering::SeqCst), 0);
        drop(tx);
        h.join().unwrap();
    }

    #[test]
    fn player_sound_subset_covers_every_sound_the_player_and_crt_on_play() {
        assert!(decode_wav(&[], WAV_RATE).is_empty(), "omitted sound returns silence cleanly");
        let player = include_str!("../android/player/src/player.rs");
        let crt = include_str!("../src/crt_on.rs");
        for sound in ALL {
            let needle = format!("Sound::{sound:?}");
            let used = player.contains(&needle) || crt.contains(&needle);
            let mapped = player_wav(sound);
            assert_eq!(mapped.is_some(), PLAYER_SOUNDS.contains(&sound), "{needle}: player_wav and PLAYER_SOUNDS must agree");
            if used {
                assert!(mapped.is_some(), "{needle} is played in player/crt_on but missing from player_wav");
            }
            if let Some(bytes) = mapped {
                assert_eq!(bytes, wav(sound), "{needle}: player_wav must match full wav");
                assert!(!decode_wav(bytes, WAV_RATE).is_empty(), "{needle}: player_wav must decode to samples");
            }
        }
    }

    #[test]
    fn ui_sounds_follow_night_volume_gain_synchronously() {
        let _guard = crate::audio::GainTestGuard::lock();
        let bank = vec![vec![16_000i16; 64]];
        for (step, expected) in [(0u8, 16_000i16), (1, 8_000), (2, 4_000), (3, 1_600)] {
            crate::audio::set_night_step(step);
            let mut voices = vec![Voice { sound: 0, pos: 0, gain: 1.0, wait: 0 }];
            let mut chunk = vec![0i16; 2 * 64];
            mix(&mut chunk, &mut voices, &bank);
            let peak = chunk.iter().map(|s| s.saturating_abs()).max().unwrap_or(0);
            assert!((peak - expected).abs() <= 4, "UI sound at night step {step}: expected ~{expected}, got {peak}");
        }
    }

    #[test]
    fn route_file_change_reopens_warm_stream_immediately_on_new_destination() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::Mutex;
        struct RouteSink {
            dest: Option<String>,
            active: Arc<AtomicUsize>,
            writes: Arc<Mutex<Vec<Option<String>>>>,
        }
        impl MixerOutput for RouteSink {
            fn ring(&self) -> Option<crate::audio::Ring> { None }
            fn write(&mut self, samples: &[i16]) -> bool {
                if samples.iter().any(|&s| s != 0) {
                    self.writes.lock().unwrap().push(self.dest.clone());
                }
                std::thread::sleep(Duration::from_millis(2));
                true
            }
            fn name(&self) -> &'static str { "route-sink" }
            fn latency_us(&mut self) -> u64 { 0 }
        }
        impl Drop for RouteSink {
            fn drop(&mut self) {
                self.active.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let wait_for = |pred: &dyn Fn() -> bool, what: &str| {
            let deadline = Instant::now() + crate::testutil::timeout(Duration::from_secs(2));
            while !pred() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(2));
            }
            assert!(pred(), "{what}");
        };

        let route: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let opened: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(Vec::new()));
        let writes: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(Vec::new()));
        let active = Arc::new(AtomicUsize::new(0));
        let max_concurrent = Arc::new(AtomicUsize::new(0));

        let (r_open, r_poll) = (route.clone(), route.clone());
        let (o2, w2, a2, m2) = (opened.clone(), writes.clone(), active.clone(), max_concurrent.clone());
        let (tx, rx) = sync_channel(16);
        let (q_tx, _q_rx) = sync_channel(8);
        let h = std::thread::spawn(move || {
            struct ResetChanging;
            impl Drop for ResetChanging {
                fn drop(&mut self) {
                    CHANGING.store(false, Ordering::Relaxed);
                }
            }
            let _reset = ResetChanging;
            mixer_with_route(
                rx,
                move |_| {
                    let cur = a2.fetch_add(1, Ordering::SeqCst) + 1;
                    m2.fetch_max(cur, Ordering::SeqCst);
                    let dest = r_open.lock().unwrap().clone();
                    o2.lock().unwrap().push(dest.clone());
                    Some(RouteSink { dest, active: a2.clone(), writes: w2.clone() })
                },
                || {
                    let (atx, arx) = sync_channel(1);
                    let _ = atx.send(true);
                    arx
                },
                q_tx,
                Some(0),
                Duration::from_secs(60),
                || false,
                move || Some(r_poll.lock().unwrap().clone()),
            );
        });

        // 1. Warm stream opens on the speaker (None) and plays on it.
        tx.send(Msg::Warm(true)).unwrap();
        tx.send(Msg::Play(Sound::Nav, 0.8, false, Instant::now(), Duration::ZERO)).unwrap();
        wait_for(&|| opened.lock().unwrap().as_slice() == [None], "initial stream must open on speaker");
        wait_for(&|| writes.lock().unwrap().contains(&None), "initial sound must play on speaker");

        // 2. Bluetooth headphones connect (None -> Some(mac)): next Play immediately drops the speaker sink
        //    BEFORE opening the Bluetooth sink and plays that very sound on Bluetooth.
        let bt = Some("AA:BB:CC:DD:EE:FF".to_string());
        *route.lock().unwrap() = bt.clone();
        tx.send(Msg::Play(Sound::Confirm, 0.8, false, Instant::now(), Duration::ZERO)).unwrap();
        wait_for(
            &|| opened.lock().unwrap().as_slice() == [None, bt.clone()],
            "connecting Bluetooth must drop speaker stream and reopen on Bluetooth immediately",
        );
        wait_for(&|| writes.lock().unwrap().contains(&bt), "confirm sound must play on Bluetooth sink");

        // 3. Unchanged Bluetooth route does not spuriously reopen.
        tx.send(Msg::Play(Sound::Nav, 0.8, false, Instant::now(), Duration::ZERO)).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(opened.lock().unwrap().len(), 2, "unchanged route must keep the open stream");

        // 4. Bluetooth headphones disconnect (Some(mac) -> None): next Play immediately drops Bluetooth and
        //    reopens on the speaker.
        *route.lock().unwrap() = None;
        writes.lock().unwrap().clear();
        tx.send(Msg::Play(Sound::Back, 0.8, false, Instant::now(), Duration::ZERO)).unwrap();
        wait_for(
            &|| opened.lock().unwrap().as_slice() == [None, bt.clone(), None],
            "disconnecting Bluetooth must drop BT stream and reopen on speaker immediately",
        );
        wait_for(&|| writes.lock().unwrap().contains(&None), "back sound must play on speaker sink");

        // 5. Idle warm stream also follows a route change automatically without waiting for a button press.
        let bt2 = Some("11:22:33:44:55:66".to_string());
        *route.lock().unwrap() = bt2.clone();
        wait_for(
            &|| opened.lock().unwrap().as_slice() == [None, bt.clone(), None, bt2.clone()],
            "idle warm stream must follow route change automatically",
        );
        assert_eq!(max_concurrent.load(Ordering::SeqCst), 1, "old ALSA stream must always close before opening the new route");

        tx.send(Msg::Warm(false)).unwrap();
        tx.send(Msg::Stop(true)).unwrap();
        drop(tx);
        h.join().unwrap();
    }
}
