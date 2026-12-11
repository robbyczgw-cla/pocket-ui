//! Bluetooth headphones and speakers: "Low latency" per device (Settings > Bluetooth, docs/user/bluetooth.md).
//!
//! ROCKNIX's PipeWire picks a Bluetooth codec in its own order, LC3 > LDAC > aptX HD > aptX > AAC > ... > SBC
//! (bluez5 `codec-loader.c`). LDAC and AAC sound best for music, but many headphones buffer them for a long time, so
//! a game's sound comes noticeably late. With Low latency on (the default for every audio device), the headphones'
//! card gets the quickest A2DP profile they offer: aptX Low Latency, then aptX, then SBC, then SBC-XQ. A headset
//! (HFP/HSP) profile is never picked. Off puts PipeWire's own choice back.
//!
//! PipeWire's bluez5 card (`bluez5-device.c`) names one A2DP profile per codec, `a2dp-sink-<codec>`, and gives the plain
//! name `a2dp-sink` to the codec it ranks highest; its description ends with "codec <name>)". A device that is also an
//! A2DP source has `a2dp-duplex` names instead. The card is read and switched with `pactl` (`-f json list cards`,
//! `set-card-profile`), the same tool pocket-ui already reads the volume with.
//!
//! A profile is switched only when it is really quicker than the one that plays: headphones already on aptX or SBC
//! are left alone, so connecting never drops the sound for nothing. A card on a headset profile or "off" is left
//! alone too (something chose it). The choice is kept per device address in `<data>/bluetooth-audio.json`; only
//! "Off" is written, so headphones nobody has touched are on. The [`Watcher`] applies it again whenever a device
//! connects: a worker thread that reads `/sys/class/bluetooth` (one directory read every few seconds) and asks
//! `pactl` only for a short while after a link came or went. Nothing of this runs on the UI thread.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::proc;

/// Where the choices are kept, in pocket-ui's data folder.
pub const FILE: &str = "bluetooth-audio.json";
/// How often the watcher looks at the Bluetooth links.
pub const CHECK_EVERY: Duration = Duration::from_secs(3);
/// How long after a link came or went the cards are asked: WirePlumber sets up the card a few seconds after the link.
pub const SETTLE: Duration = Duration::from_secs(20);
/// `pactl set-card-profile` waits for the headphones to take the new codec.
const SET: Duration = Duration::from_secs(8);

// --- profiles and cards -------------------------------------------------------------------------------------------

/// One profile of a Bluetooth card, as `pactl -f json list cards` lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub name: String,
    pub description: String,
    pub priority: i64,
    pub available: bool,
}

/// An A2DP playback profile: `a2dp-sink`, `a2dp-sink-<codec>`, or the duplex forms. Never a headset one.
fn a2dp(name: &str) -> bool {
    ["a2dp-sink", "a2dp-duplex"].iter().any(|base| name == *base || name.strip_prefix(base).is_some_and(|r| r.starts_with('-')))
}

/// PipeWire's codec name for a codec's description: "aptX-LL" is `aptx_ll`, "SBC-XQ" `sbc_xq`, "aptX HD" `aptx_hd`.
fn codec_of_description(description: &str) -> Option<String> {
    let (_, rest) = description.rsplit_once("codec ")?;
    let words = rest.trim_end().strip_suffix(')').unwrap_or(rest).trim();
    (!words.is_empty()).then(|| words.to_ascii_lowercase().replace([' ', '-'], "_"))
}

impl Profile {
    pub fn is_a2dp(&self) -> bool {
        a2dp(&self.name)
    }

    /// The codec of an A2DP profile: from the name (`a2dp-sink-aptx_ll`), or for the plain `a2dp-sink` from the
    /// description ("High Fidelity Playback (A2DP Sink, codec LDAC)").
    pub fn codec(&self) -> Option<String> {
        if !self.is_a2dp() {
            return None;
        }
        let from_name = ["a2dp-sink-", "a2dp-duplex-"].iter().find_map(|p| self.name.strip_prefix(p)).filter(|c| !c.is_empty());
        from_name.map(str::to_string).or_else(|| codec_of_description(&self.description))
    }
}

/// How quick a codec is for games, quickest first; `None` for one never picked for speed (LDAC, AAC, aptX HD, ...).
pub fn quick_rank(codec: &str) -> Option<u8> {
    match codec {
        "aptx_ll" => Some(0),
        "aptx" => Some(1),
        "sbc" => Some(2),
        "sbc_xq" => Some(3),
        _ => None,
    }
}

/// Whether a switch is worth it: SBC and SBC-XQ are equally quick, so one never replaces the other.
fn tier(codec: Option<&str>) -> u8 {
    match codec.and_then(quick_rank) {
        Some(0) => 0,
        Some(1) => 1,
        Some(_) => 2,
        None => 3,
    }
}

/// A Bluetooth audio card (`bluez_card.AA_BB_CC_DD_EE_FF`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    pub name: String,
    /// "AA:BB:CC:DD:EE:FF", upper case.
    pub address: Option<String>,
    /// The device says it is a game controller (some have a headset jack): never touched.
    pub gamepad: bool,
    pub profiles: Vec<Profile>,
    pub active: Option<String>,
}

impl Card {
    fn profile(&self, name: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.name == name)
    }

    fn active_profile(&self) -> Option<&Profile> {
        self.active.as_deref().and_then(|a| self.profile(a))
    }

    /// The codec that plays now, when an A2DP profile is active.
    pub fn active_codec(&self) -> Option<String> {
        self.active_profile().and_then(Profile::codec)
    }

    fn a2dp(&self) -> impl Iterator<Item = &Profile> {
        self.profiles.iter().filter(|p| p.available && p.is_a2dp())
    }

    /// The quickest A2DP profile the device offers: aptX Low Latency, aptX, SBC, SBC-XQ.
    pub fn quickest(&self) -> Option<&Profile> {
        self.a2dp().filter_map(|p| Some((quick_rank(&p.codec()?)?, p))).min_by_key(|(r, _)| *r).map(|(_, p)| p)
    }

    /// PipeWire's own choice: the plain `a2dp-sink` (or `a2dp-duplex`), else the A2DP profile it ranks highest.
    pub fn standard(&self) -> Option<&Profile> {
        self.a2dp()
            .find(|p| p.name == "a2dp-sink" || p.name == "a2dp-duplex")
            .or_else(|| self.a2dp().max_by_key(|p| p.priority))
    }

    /// The profile to switch to for `low_latency`, or `None` to leave the card as it is: it already plays the right
    /// kind of codec, it is a controller, or no A2DP profile plays (a headset profile, "off", nothing known).
    pub fn wanted(&self, low_latency: bool) -> Option<&Profile> {
        if self.gamepad {
            return None;
        }
        let active = self.active_profile().filter(|p| p.is_a2dp())?;
        if low_latency {
            let quick = self.quickest()?;
            (tier(quick.codec().as_deref()) < tier(active.codec().as_deref())).then_some(quick)
        } else {
            let standard = self.standard()?;
            (standard.name != active.name).then_some(standard)
        }
    }
}

/// The address of a `bluez_card.AA_BB_CC_DD_EE_FF` (or `bluez_output.AA_BB_...` node) name.
fn address_of_name(name: &str) -> Option<String> {
    crate::audio_route::sink_address(&format!("bluez_output.{}", name.split_once('.')?.1))
}

/// The Bluetooth cards in `pactl -f json list cards`; other cards and anything unreadable are left out.
pub fn parse_cards(json: &str) -> Vec<Card> {
    let Ok(serde_json::Value::Array(all)) = serde_json::from_str::<serde_json::Value>(json) else { return Vec::new() };
    all.iter()
        .filter_map(|c| {
            let name = c["name"].as_str()?;
            if !name.starts_with("bluez_card.") {
                return None;
            }
            let props = &c["properties"];
            let prop = |k: &str| props[k].as_str();
            let address = prop("api.bluez5.address").and_then(crate::bluetooth::address).or_else(|| address_of_name(name));
            let gamepad = prop("device.icon_name").is_some_and(|i| i.starts_with("input-gaming")) || prop("device.form_factor") == Some("gamepad");
            let mut profiles: Vec<Profile> = c["profiles"]
                .as_object()
                .map(|ps| {
                    ps.iter()
                        .map(|(n, p)| Profile {
                            name: n.clone(),
                            description: p["description"].as_str().unwrap_or_default().to_string(),
                            priority: p["priority"].as_i64().unwrap_or(0),
                            available: p["available"].as_bool().unwrap_or(true),
                        })
                        .collect()
                })
                .unwrap_or_default();
            // PipeWire's order, best first.
            profiles.sort_by_key(|p| std::cmp::Reverse(p.priority));
            Some(Card {
                name: name.to_string(),
                address,
                gamepad,
                profiles,
                active: c["active_profile"].as_str().map(str::to_string),
            })
        })
        .collect()
}

// --- what is kept -----------------------------------------------------------------------------------------------

/// The devices whose Low latency was switched off; every other one is on.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Choices {
    #[serde(default)]
    pub low_latency_off: BTreeSet<String>,
}

impl Choices {
    /// The saved choices; none (all on) when the file is missing or unreadable.
    pub fn load(dir: &Path) -> Choices {
        std::fs::read(dir.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        crate::fsutil::write_atomic(&dir.join(FILE), &json)
    }

    pub fn low_latency(&self, address: &str) -> bool {
        !self.low_latency_off.contains(&address.to_ascii_uppercase())
    }

    pub fn set(&mut self, address: &str, on: bool) {
        let address = address.to_ascii_uppercase();
        if on {
            self.low_latency_off.remove(&address);
        } else {
            self.low_latency_off.insert(address);
        }
    }
}

// --- the seam ---------------------------------------------------------------------------------------------------

/// What Low latency needs from PipeWire. `Pactl` is the real one, `MockProfiles` stands in for tests, `--snapshot` and
/// the virtual device. Every call may take seconds: call them from a worker thread.
pub trait Profiles: Send + Sync {
    fn cards(&self) -> Result<Vec<Card>, String>;
    fn set(&self, card: &str, profile: &str) -> Result<(), String>;
}

pub struct Pactl {
    program: PathBuf,
}

impl Pactl {
    /// `None` without `pactl` (the Brick, a desktop without PipeWire's tools).
    pub fn system() -> Option<Pactl> {
        ["/usr/bin/pactl", "/bin/pactl"].iter().map(PathBuf::from).find(|p| p.exists()).map(Pactl::with)
    }

    pub fn with(program: impl Into<PathBuf>) -> Pactl {
        Pactl { program: program.into() }
    }

    fn run(&self, args: &[&str], timeout: Duration) -> Result<String, String> {
        let mut cmd = Command::new(&self.program);
        cmd.args(args).env("LC_ALL", "C");
        let out = proc::run_with_timeout(&mut cmd, timeout).map_err(|e| format!("pactl {}: {e}", args.join(" ")))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(format!("pactl {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()))
        }
    }
}

impl Profiles for Pactl {
    fn cards(&self) -> Result<Vec<Card>, String> {
        self.run(&["-f", "json", "list", "cards"], proc::HELPER).map(|out| parse_cards(&out))
    }

    fn set(&self, card: &str, profile: &str) -> Result<(), String> {
        self.run(&["set-card-profile", card, profile], SET).map(|_| ())
    }
}

/// Imagined cards, switched in memory.
pub struct MockProfiles {
    cards: Mutex<Vec<Card>>,
    pub calls: Mutex<Vec<String>>,
}

impl MockProfiles {
    pub fn new(cards: Vec<Card>) -> MockProfiles {
        MockProfiles {
            cards: Mutex::new(cards),
            calls: Mutex::new(Vec::new()),
        }
    }

    /// The cards of connected devices change as they come and go.
    pub fn replace(&self, cards: Vec<Card>) {
        *self.cards.lock().unwrap_or_else(|e| e.into_inner()) = cards;
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Profiles for MockProfiles {
    fn cards(&self) -> Result<Vec<Card>, String> {
        Ok(self.cards.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }

    fn set(&self, card: &str, profile: &str) -> Result<(), String> {
        self.calls.lock().unwrap_or_else(|e| e.into_inner()).push(format!("{card} {profile}"));
        let mut cards = self.cards.lock().unwrap_or_else(|e| e.into_inner());
        match cards.iter_mut().find(|c| c.name == card) {
            Some(c) if c.profile(profile).is_some() => {
                c.active = Some(profile.to_string());
                Ok(())
            }
            _ => Err(format!("Failure: No such entity ({card} {profile})")),
        }
    }
}

/// A card as PipeWire lists it for headphones with the given codecs, best first (the first gets the plain name), and
/// a headset profile; `active` names the active profile.
pub fn card_with(address: &str, codecs: &[&str], active: &str) -> Card {
    fn describe(c: &str) -> &str {
        match c {
        "sbc" => "SBC",
        "sbc_xq" => "SBC-XQ",
        "aac" => "AAC",
        "aptx" => "aptX",
        "aptx_hd" => "aptX HD",
        "aptx_ll" => "aptX-LL",
        "ldac" => "LDAC",
        other => other,
        }
    }
    let mut profiles = vec![Profile {
        name: "off".into(),
        description: "Off".into(),
        priority: 0,
        available: true,
    }];
    for (i, c) in codecs.iter().enumerate() {
        profiles.push(Profile {
            name: if i == 0 { "a2dp-sink".into() } else { format!("a2dp-sink-{c}") },
            description: format!("High Fidelity Playback (A2DP Sink, codec {})", describe(c)),
            priority: 128 + (codecs.len() - i) as i64,
            available: true,
        });
    }
    for (name, codec, priority) in [("headset-head-unit", "mSBC", 2), ("headset-head-unit-cvsd", "CVSD", 1)] {
        profiles.push(Profile {
            name: name.into(),
            description: format!("Headset Head Unit (HSP/HFP, codec {codec})"),
            priority,
            available: true,
        });
    }
    Card {
        name: format!("bluez_card.{}", address.replace(':', "_")),
        address: Some(address.to_string()),
        gamepad: false,
        profiles,
        active: Some(active.to_string()),
    }
}

/// The speaker of the demo room (`bluetooth::demo_devices`): AAC first, as many speakers offer, then SBC.
pub fn demo_cards() -> Vec<Card> {
    vec![card_with("A0:5A:5D:11:22:33", &["aac", "sbc", "sbc_xq"], "a2dp-sink")]
}

// --- applying it ----------------------------------------------------------------------------------------------

/// What applying the choice did to a device.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// Switched; the codec that plays now.
    Switched(Option<String>),
    /// Nothing to switch; the codec that plays.
    Already(Option<String>),
    /// No card for it: not connected (the choice applies when it connects).
    NotConnected,
    /// Left as it is: a controller, or a headset profile or "off" is active.
    Left,
}

/// Applies `low_latency` to one card.
pub fn apply_card(p: &dyn Profiles, card: &Card, low_latency: bool) -> Result<Outcome, String> {
    if card.gamepad || !card.active_profile().is_some_and(Profile::is_a2dp) {
        return Ok(Outcome::Left);
    }
    match card.wanted(low_latency) {
        Some(to) => {
            p.set(&card.name, &to.name)?;
            Ok(Outcome::Switched(to.codec()))
        }
        None => Ok(Outcome::Already(card.active_codec())),
    }
}

/// Applies `low_latency` to the device at `address`, when it is connected.
pub fn apply_to(p: &dyn Profiles, address: &str, low_latency: bool) -> Result<Outcome, String> {
    let cards = p.cards()?;
    match cards.iter().find(|c| c.address.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(address))) {
        Some(card) => apply_card(p, card, low_latency),
        None => Ok(Outcome::NotConnected),
    }
}

/// The codec's name as a player knows it.
pub fn codec_word(codec: &str) -> String {
    match codec {
        "sbc" => "SBC".into(),
        "sbc_xq" => "SBC-XQ".into(),
        "aac" => "AAC".into(),
        "aac_eld" => "AAC-ELD".into(),
        "aptx" => "aptX".into(),
        "aptx_hd" => "aptX HD".into(),
        "aptx_ll" => "aptX Low Latency".into(),
        "ldac" => "LDAC".into(),
        "faststream" => "FastStream".into(),
        other => other.to_ascii_uppercase(),
    }
}

/// Applies the choices to cards as devices connect. `step` is called every [`CHECK_EVERY`] with the links in
/// `/sys/class/bluetooth`; for [`SETTLE`] after they changed (and at the start) it asks for the cards and handles each
/// new one once. A card that has no A2DP profile active yet ("off" while it sets up) is asked again at the next step.
#[derive(Default)]
pub struct Watcher {
    links: Option<Option<Vec<String>>>,
    until: Option<Instant>,
    handled: BTreeSet<String>,
}

impl Watcher {
    pub fn step(&mut self, p: &dyn Profiles, choices: &Choices, links: Option<Vec<String>>, now: Instant) -> Vec<(String, Outcome)> {
        if self.links.as_ref() != Some(&links) {
            self.until = Some(now + SETTLE);
            self.links = Some(links.clone());
        }
        if self.until.is_none_or(|u| now >= u) {
            self.until = None;
            return Vec::new();
        }
        // No link, no Bluetooth card: nothing to ask (and nothing handled any more).
        if links.as_ref().is_some_and(|l| l.is_empty()) {
            self.handled.clear();
            return Vec::new();
        }
        let cards = match p.cards() {
            Ok(c) => c,
            Err(e) => {
                eprintln!("bluetooth audio: {e}");
                return Vec::new();
            }
        };
        self.handled.retain(|n| cards.iter().any(|c| c.name == *n));
        let mut done = Vec::new();
        for card in &cards {
            if self.handled.contains(&card.name) {
                continue;
            }
            let Some(address) = card.address.as_deref() else { continue };
            let settled = card.gamepad || card.active.as_deref().is_some_and(|a| a != "off");
            if !settled {
                continue;
            }
            match apply_card(p, card, choices.low_latency(address)) {
                Ok(outcome) => {
                    self.handled.insert(card.name.clone());
                    done.push((card.name.clone(), outcome));
                }
                Err(e) => eprintln!("bluetooth audio: {e}"),
            }
        }
        done
    }
}

/// Starts the watcher on its own thread; it ends when `stop` is set.
pub fn watch(p: Arc<dyn Profiles>, choices: Arc<Mutex<Choices>>, links: impl Fn() -> Option<Vec<String>> + Send + 'static, stop: Arc<AtomicBool>) {
    let spawned = std::thread::Builder::new().name("bt-latency".into()).spawn(move || {
        let mut w = Watcher::default();
        while !stop.load(Ordering::Relaxed) {
            let now_choices = choices.lock().unwrap_or_else(|e| e.into_inner()).clone();
            for (card, outcome) in w.step(&*p, &now_choices, links(), Instant::now()) {
                if let Outcome::Switched(codec) = outcome {
                    println!("bluetooth audio: {card} now plays {}", codec.as_deref().map_or_else(|| "?".into(), codec_word));
                }
            }
            let until = Instant::now() + CHECK_EVERY;
            while !stop.load(Ordering::Relaxed) && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    });
    if let Err(e) = spawned {
        eprintln!("bluetooth audio: can't start the watcher: {e}");
    }
}

/// The links in `/sys/class/bluetooth` (`hci0:3585`), `None` when it can't be read.
pub fn system_links() -> Option<Vec<String>> {
    let dir = std::fs::read_dir("/sys/class/bluetooth").ok()?;
    Some(crate::audio_route::connections(dir.filter_map(|e| e.ok()?.file_name().into_string().ok())))
}

// --- for the report ---------------------------------------------------------------------------------------------

/// The Bluetooth sinks in `pactl -f json list sinks` and their cards, as lines for a problem report: codec, profile,
/// whether it is the default sink, PipeWire's latency, the A2DP codecs the card offers and the Low latency choice.
/// No address and no name: they are a person's devices.
pub fn report_lines(sinks_json: &str, cards_json: &str, default_sink: Option<&str>, choices: &Choices) -> Vec<String> {
    let Ok(serde_json::Value::Array(sinks)) = serde_json::from_str::<serde_json::Value>(sinks_json) else { return Vec::new() };
    let cards = parse_cards(cards_json);
    let mut lines = Vec::new();
    for (i, s) in sinks.iter().filter(|s| s["name"].as_str().is_some_and(|n| n.starts_with("bluez_output."))).enumerate() {
        let name = s["name"].as_str().unwrap_or_default();
        let props = &s["properties"];
        let prop = |k: &str| props[k].as_str().filter(|v| !v.is_empty());
        let address = prop("api.bluez5.address").and_then(crate::bluetooth::address).or_else(|| crate::audio_route::sink_address(name));
        let card = address.as_deref().and_then(|a| cards.iter().find(|c| c.address.as_deref() == Some(a)));
        let n = i + 1;
        lines.push(format!("sink_{n} = {}", if default_sink == Some(name) { "default" } else { "not the default" }));
        lines.push(format!("sink_{n}_codec = {}", prop("api.bluez5.codec").unwrap_or("unknown")));
        lines.push(format!("sink_{n}_profile = {}", prop("api.bluez5.profile").or(card.and_then(|c| c.active.as_deref())).unwrap_or("unknown")));
        let us = |k: &str| s["latency"][k].as_f64().map_or_else(|| "unknown".to_string(), |v| format!("{:.1} ms", v / 1000.0));
        lines.push(format!("sink_{n}_latency = {} (configured {})", us("actual"), us("configured")));
        if let Some(c) = card {
            let codecs: Vec<String> = c.a2dp().filter_map(Profile::codec).collect();
            lines.push(format!("sink_{n}_a2dp_codecs = {}", if codecs.is_empty() { "none".into() } else { codecs.join(", ") }));
        }
        lines.push(format!(
            "sink_{n}_low_latency = {}",
            match address.as_deref() {
                Some(a) if choices.low_latency(a) => "on",
                Some(_) => "off (switched off)",
                None => "unknown",
            }
        ));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "AC:80:0A:12:34:56";

    fn mock(cards: Vec<Card>) -> MockProfiles {
        MockProfiles::new(cards)
    }

    fn picked(codecs: &[&str], active: &str) -> Option<String> {
        card_with(HEAD, codecs, active).wanted(true).and_then(Profile::codec)
    }

    // --- which profile ---

    #[test]
    fn ldac_aac_and_sbc_headphones_get_sbc() {
        assert_eq!(picked(&["ldac", "aac", "sbc", "sbc_xq"], "a2dp-sink").as_deref(), Some("sbc"));
        let p = mock(vec![card_with(HEAD, &["ldac", "aac", "sbc", "sbc_xq"], "a2dp-sink")]);
        assert_eq!(apply_to(&p, HEAD, true), Ok(Outcome::Switched(Some("sbc".into()))));
        assert_eq!(p.calls(), ["bluez_card.AC_80_0A_12_34_56 a2dp-sink-sbc"]);
        assert_eq!(p.cards().unwrap()[0].active_codec().as_deref(), Some("sbc"), "SBC plays now");
    }

    #[test]
    fn aptx_aac_and_sbc_headphones_get_aptx() {
        assert_eq!(picked(&["aptx", "aac", "sbc"], "a2dp-sink"), None, "aptX already plays: nothing to switch");
        assert_eq!(picked(&["aac", "aptx", "sbc"], "a2dp-sink").as_deref(), Some("aptx"));
        assert_eq!(picked(&["aptx_hd", "aptx", "aac", "sbc"], "a2dp-sink").as_deref(), Some("aptx"));
    }

    #[test]
    fn aptx_low_latency_beats_aptx() {
        assert_eq!(picked(&["ldac", "aptx", "aptx_ll", "sbc"], "a2dp-sink").as_deref(), Some("aptx_ll"));
        assert_eq!(picked(&["aptx", "aptx_ll", "sbc"], "a2dp-sink").as_deref(), Some("aptx_ll"), "aptX plays, aptX LL is quicker");
        assert_eq!(picked(&["aptx", "aptx_ll", "sbc"], "a2dp-sink-aptx_ll"), None);
    }

    #[test]
    fn sbc_is_not_swapped_for_sbc_xq_or_back() {
        assert_eq!(picked(&["aac", "sbc", "sbc_xq"], "a2dp-sink-sbc_xq"), None, "equally quick: no drop in the sound");
        assert_eq!(picked(&["aac", "sbc", "sbc_xq"], "a2dp-sink-sbc"), None);
        assert_eq!(picked(&["aac", "sbc_xq"], "a2dp-sink").as_deref(), Some("sbc_xq"), "SBC-XQ when there is no plain SBC");
        assert_eq!(picked(&["sbc"], "a2dp-sink"), None, "SBC-only headphones already play it");
    }

    #[test]
    fn a_headset_profile_is_never_picked_nor_replaced() {
        // Only headset profiles besides "off": nothing to pick.
        let mut hfp = card_with(HEAD, &[], "headset-head-unit");
        assert_eq!(hfp.wanted(true), None);
        hfp.active = Some("off".into());
        assert_eq!(hfp.wanted(true), None);
        // A headset profile in use (a microphone is open) is left alone, on and off.
        let card = card_with(HEAD, &["ldac", "sbc"], "headset-head-unit");
        assert_eq!(card.wanted(true), None);
        assert_eq!(card.wanted(false), None);
        let p = mock(vec![card]);
        assert_eq!(apply_to(&p, HEAD, true), Ok(Outcome::Left));
        assert!(p.calls().is_empty());
        // Whatever is offered, the pick is an A2DP profile.
        for codecs in [&["ldac", "aac", "sbc"][..], &["aptx_ll"], &["aac"], &["sbc_xq", "sbc"]] {
            if let Some(p) = card_with(HEAD, codecs, "a2dp-sink").wanted(true) {
                assert!(p.name.starts_with("a2dp-sink"), "{codecs:?}: {}", p.name);
            }
        }
    }

    #[test]
    fn aac_only_headphones_stay_as_they_are() {
        assert_eq!(picked(&["aac"], "a2dp-sink"), None);
        let p = mock(vec![card_with(HEAD, &["aac"], "a2dp-sink")]);
        assert_eq!(apply_to(&p, HEAD, true), Ok(Outcome::Already(Some("aac".into()))));
        assert!(p.calls().is_empty());
    }

    #[test]
    fn off_puts_pipewires_own_choice_back() {
        let p = mock(vec![card_with(HEAD, &["ldac", "aac", "sbc"], "a2dp-sink-sbc")]);
        assert_eq!(apply_to(&p, HEAD, false), Ok(Outcome::Switched(Some("ldac".into()))));
        assert_eq!(p.calls(), ["bluez_card.AC_80_0A_12_34_56 a2dp-sink"]);
        assert_eq!(apply_to(&p, HEAD, false), Ok(Outcome::Already(Some("ldac".into()))), "and stays there");
        assert_eq!(p.calls().len(), 1);
    }

    #[test]
    fn a_controller_card_is_never_touched() {
        let mut pad = card_with(HEAD, &["aac", "sbc"], "a2dp-sink");
        pad.gamepad = true;
        let p = mock(vec![pad]);
        assert_eq!(apply_to(&p, HEAD, true), Ok(Outcome::Left));
        assert!(p.calls().is_empty());
        let json = r#"[{"name":"bluez_card.AC_80_0A_12_34_56","properties":{"device.icon_name":"input-gaming"},"profiles":{},"active_profile":"off"}]"#;
        assert!(parse_cards(json)[0].gamepad);
    }

    #[test]
    fn a_device_that_is_not_connected_has_no_card() {
        let p = mock(Vec::new());
        assert_eq!(apply_to(&p, HEAD, true), Ok(Outcome::NotConnected));
    }

    // --- reading pactl ---

    const CARDS: &str = include_str!("fixtures/pactl-cards-bluetooth.json");
    const SINKS: &str = include_str!("fixtures/pactl-sinks-bluetooth.json");

    #[test]
    fn pactl_cards_give_the_bluetooth_card_with_its_codecs() {
        let cards = parse_cards(CARDS);
        assert_eq!(cards.len(), 1, "the speaker's own card is no Bluetooth card");
        let c = &cards[0];
        assert_eq!(c.address.as_deref(), Some(HEAD));
        assert_eq!(c.active.as_deref(), Some("a2dp-sink"));
        assert_eq!(c.active_codec().as_deref(), Some("ldac"), "the plain name's codec comes from its description");
        let codecs: Vec<String> = c.a2dp().filter_map(Profile::codec).collect();
        assert_eq!(codecs, ["ldac", "aac", "sbc", "sbc_xq"]);
        assert_eq!(c.wanted(true).map(|p| p.name.as_str()), Some("a2dp-sink-sbc"));
        assert_eq!(c.standard().map(|p| p.name.as_str()), Some("a2dp-sink"));
        assert!(parse_cards("").is_empty() && parse_cards("{}").is_empty() && parse_cards("[1,2]").is_empty());
    }

    #[test]
    fn duplex_and_odd_profile_names() {
        assert!(a2dp("a2dp-sink") && a2dp("a2dp-sink-aptx_ll") && a2dp("a2dp-duplex-sbc"));
        assert!(!a2dp("a2dp-source") && !a2dp("headset-head-unit") && !a2dp("bap-sink") && !a2dp("a2dp-sinkx") && !a2dp("off"));
        assert_eq!(codec_of_description("High Fidelity Duplex (A2DP Source/Sink, codec aptX-LL)").as_deref(), Some("aptx_ll"));
        assert_eq!(codec_of_description("High Fidelity Playback (A2DP Sink, codec aptX HD)").as_deref(), Some("aptx_hd"));
        assert_eq!(codec_of_description("High Fidelity Playback (A2DP Sink)"), None);
    }

    #[test]
    fn the_real_backend_reads_and_switches_through_pactl() {
        let dir = crate::testutil::TestDir::new("pactl");
        let log = dir.join("calls");
        let cards = crate::testutil::manifest_dir().join("src/fixtures/pactl-cards-bluetooth.json");
        let script = format!(
            "#!/bin/sh\necho \"$*\" >> {log}\ncase \"$*\" in\n  \"-f json list cards\") cat {cards} ;;\n  set-card-profile*) ;;\n  *) echo nope >&2; exit 1 ;;\nesac\n",
            log = log.display(),
            cards = cards.display()
        );
        let prog = dir.join("pactl");
        crate::testutil::write_executable(&prog, script);
        let p = Pactl::with(&prog);
        assert_eq!(apply_to(&p, HEAD, true), Ok(Outcome::Switched(Some("sbc".into()))));
        let calls = std::fs::read_to_string(&log).unwrap();
        assert_eq!(calls, "-f json list cards\nset-card-profile bluez_card.AC_80_0A_12_34_56 a2dp-sink-sbc\n");
    }

    // --- kept per device ---

    #[test]
    fn every_device_starts_on_and_off_is_kept_per_address() {
        let dir = crate::testutil::TestDir::new("bt-choices");
        let fresh = Choices::load(&dir);
        assert!(fresh.low_latency(HEAD), "on out of the box");
        let mut c = fresh.clone();
        c.set(&HEAD.to_lowercase(), false);
        c.save(&dir).unwrap();
        let back = Choices::load(&dir);
        assert!(!back.low_latency(HEAD), "off survives a restart");
        assert!(back.low_latency("11:22:33:44:55:66"), "other headphones stay on");
        let mut on = back.clone();
        on.set(HEAD, true);
        on.save(&dir).unwrap();
        assert!(Choices::load(&dir).low_latency(HEAD));
        std::fs::write(dir.join(FILE), b"{broken").unwrap();
        assert!(Choices::load(&dir).low_latency(HEAD), "a broken file counts as on");
    }

    // --- reconnecting ---

    #[test]
    fn headphones_that_connect_get_the_quick_profile_once() {
        let p = mock(Vec::new());
        let mut w = Watcher::default();
        let t0 = Instant::now();
        let choices = Choices::default();
        assert!(w.step(&p, &choices, Some(Vec::new()), t0).is_empty());
        // The link comes; the card follows a moment later, "off" while it sets up.
        let link = Some(vec!["hci0:3585".to_string()]);
        let mut card = card_with(HEAD, &["ldac", "aac", "sbc"], "off");
        p.replace(vec![card.clone()]);
        assert!(w.step(&p, &choices, link.clone(), t0 + CHECK_EVERY).is_empty(), "not set up yet");
        card.active = Some("a2dp-sink".into());
        p.replace(vec![card.clone()]);
        let done = w.step(&p, &choices, link.clone(), t0 + CHECK_EVERY * 2);
        assert_eq!(done, [(card.name.clone(), Outcome::Switched(Some("sbc".into())))]);
        // Handled: the next steps leave it alone, also when the player chose otherwise meanwhile.
        assert!(w.step(&p, &choices, link.clone(), t0 + CHECK_EVERY * 3).is_empty());
        assert_eq!(p.calls().len(), 1);
        // Gone and back (a sleep, switched off and on): it gets the profile again.
        p.replace(Vec::new());
        w.step(&p, &choices, Some(Vec::new()), t0 + CHECK_EVERY * 4);
        p.replace(vec![card.clone()]);
        let again = w.step(&p, &choices, Some(vec!["hci0:3600".to_string()]), t0 + CHECK_EVERY * 5);
        assert_eq!(again.len(), 1);
        assert_eq!(p.calls().len(), 2);
    }

    #[test]
    fn headphones_switched_off_get_pipewires_choice_back_on_reconnect() {
        let mut card = card_with(HEAD, &["ldac", "sbc"], "a2dp-sink-sbc");
        let p = mock(vec![card.clone()]);
        let mut choices = Choices::default();
        choices.set(HEAD, false);
        let mut w = Watcher::default();
        let done = w.step(&p, &choices, Some(vec!["hci0:1".into()]), Instant::now());
        assert_eq!(done, [(card.name.clone(), Outcome::Switched(Some("ldac".into())))]);
        // Already on PipeWire's choice: nothing is switched.
        card.active = Some("a2dp-sink".into());
        let p = mock(vec![card]);
        let mut w = Watcher::default();
        w.step(&p, &choices, Some(vec!["hci0:1".into()]), Instant::now());
        assert!(p.calls().is_empty());
    }

    #[test]
    fn the_watcher_is_quiet_without_links_and_after_settling() {
        struct Counting(Mutex<usize>);
        impl Profiles for Counting {
            fn cards(&self) -> Result<Vec<Card>, String> {
                *self.0.lock().unwrap() += 1;
                Ok(Vec::new())
            }
            fn set(&self, _: &str, _: &str) -> Result<(), String> {
                Ok(())
            }
        }
        let p = Counting(Mutex::new(0));
        let mut w = Watcher::default();
        let t0 = Instant::now();
        for i in 0..20 {
            w.step(&p, &Choices::default(), Some(Vec::new()), t0 + CHECK_EVERY * i);
        }
        assert_eq!(*p.0.lock().unwrap(), 0, "no link: pactl is never asked");
        let link = Some(vec!["hci0:7".to_string()]);
        for i in 0..20 {
            w.step(&p, &Choices::default(), link.clone(), t0 + CHECK_EVERY * (20 + i));
        }
        let asked = *p.0.lock().unwrap();
        assert!(asked > 0 && asked as u32 <= SETTLE.as_secs() as u32 / CHECK_EVERY.as_secs() as u32 + 1, "asked {asked} times");
    }

    // --- the report ---

    #[test]
    fn the_report_names_codec_and_profile_but_no_address() {
        let mut choices = Choices::default();
        let lines = report_lines(SINKS, CARDS, Some("bluez_output.AC_80_0A_12_34_56.1"), &choices).join("\n");
        assert!(lines.contains("sink_1 = default"), "{lines}");
        assert!(lines.contains("sink_1_codec = ldac"), "{lines}");
        assert!(lines.contains("sink_1_profile = a2dp-sink"), "{lines}");
        assert!(lines.contains("sink_1_a2dp_codecs = ldac, aac, sbc, sbc_xq"), "{lines}");
        assert!(lines.contains("sink_1_low_latency = on"), "{lines}");
        assert!(lines.contains("sink_1_latency = "), "{lines}");
        for private in ["AC:80", "AC_80", "ac:80", "WH-1000"] {
            assert!(!lines.contains(private), "{private} in {lines}");
        }
        choices.set(HEAD, false);
        assert!(report_lines(SINKS, CARDS, None, &choices).join("\n").contains("sink_1_low_latency = off"));
        assert!(report_lines("[]", CARDS, None, &choices).is_empty(), "no Bluetooth sink: nothing");
        assert!(report_lines("garbage", "", None, &choices).is_empty());
    }
}
