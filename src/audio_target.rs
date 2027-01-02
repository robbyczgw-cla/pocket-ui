//! The output that games and menu sounds should use on a host without PipeWire, where nothing moves an open stream:
//! BaseOS on the H700 (`baseos`) and the PaperPlane system (`paperplane`).
//!
//! - [`active_target`] asks the host's own source for the wanted output. The order is the same everywhere:
//!   `Bluetooth > HDMI > USB-C audio > Codec`.
//! - The ALSA backend opens it and reports the output it really got (`Sink::opened_target`): a busy or missing one falls
//!   back to the codec. `audio::RouteState` and the menu's mixer (`ui_sound`) compare the two and try again a few times.
//! - PaperPlane plays Bluetooth sound through a loopback sound card, which its relay copies to the headphones. Only
//!   `/run/ppbt/summary` says whether headphones are there ([`paperplane_target_in`]). `/run/ppbt/audio_card` stays behind
//!   after they disconnect. The card number in it is only checked and never becomes part of an ALSA name or a command.
//! - PaperPlane's sound over HDMI is wanted while `$BRICK_RUN/audio-route` says `HDMI` and that card can play. The sound
//!   module stays loaded after the cable is gone, so the card alone says nothing.
//! - The Brick keeps its own route file (`audio_route::brick_route`).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// What carries the sound to Bluetooth headphones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BtSink {
    /// BlueALSA's own PCM, opened by the headphones' address.
    BlueAlsa(String),
    /// PaperPlane's loopback card. Its relay picks the headphones.
    Loopback,
}

/// An output, wanted or opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AudioTarget {
    Bluetooth(BtSink),
    Hdmi,
    Usb { card: u32, device: u32 },
    Codec,
}

impl AudioTarget {
    /// Stable string key for stream route-change tracking (`ui_sound::live_route`).
    pub fn route_key(&self) -> String {
        match self {
            AudioTarget::Bluetooth(BtSink::BlueAlsa(mac)) => format!("bt:{mac}"),
            AudioTarget::Bluetooth(BtSink::Loopback) => "bt:loopback".into(),
            AudioTarget::Hdmi => "hdmi".into(),
            AudioTarget::Usb { card, device } => format!("usb:{card}:{device}"),
            AudioTarget::Codec => "codec".into(),
        }
    }

    pub fn from_route_key(key: &str) -> Option<Self> {
        match key {
            "codec" => return Some(AudioTarget::Codec),
            "hdmi" => return Some(AudioTarget::Hdmi),
            "bt:loopback" => return Some(AudioTarget::Bluetooth(BtSink::Loopback)),
            _ => {}
        }
        if let Some(mac) = key.strip_prefix("bt:") {
            return Some(AudioTarget::Bluetooth(BtSink::BlueAlsa(mac.to_string())));
        }
        let (card, device) = key.strip_prefix("usb:")?.split_once(':')?;
        Some(AudioTarget::Usb { card: card.parse().ok()?, device: device.parse().ok()? })
    }

    pub fn is_bluetooth(&self) -> bool {
        matches!(self, AudioTarget::Bluetooth(_))
    }

    /// The host's `volume` has work to do when the sound comes to or leaves this output: a USB mixer to set up, or
    /// PaperPlane's headphones, which keep a level of their own.
    pub fn needs_volume_sync(&self) -> bool {
        matches!(self, AudioTarget::Usb { .. } | AudioTarget::Bluetooth(BtSink::Loopback))
    }
}

/// Whether this host names its output through [`active_target`].
pub fn tracked_host() -> bool {
    crate::card_host::here()
}

/// The output the host wants now. None where PipeWire or the Brick's route file decides.
pub fn active_target() -> Option<AudioTarget> {
    if crate::baseos::host() {
        return Some(crate::baseos::active_audio_target());
    }
    crate::paperplane::host().then(|| {
        paperplane_target_in(&env_path("PPBT_RUN", "/run/ppbt"), &env_path("BRICK_RUN", "/run/pocket-ui"), &env_path("POCKETUI_PROC_ASOUND", "/proc/asound"))
    })
}

/// Whether the sound goes to a codec that is silent (`codec-silent`, from the `volume` script): PaperPlane's, or the one
/// on a TrimUI running pocket-ui's own card. With its outputs off such a codec's clock stands (docs/H700-VOLUME.md), so
/// nothing reads a stream that opens now.
pub fn codec_may_stand() -> bool {
    let marked = |run: &str| env_path("BRICK_RUN", run).join("codec-silent").exists();
    if crate::paperplane::host() {
        return active_target() == Some(AudioTarget::Codec) && marked("/run/pocket-ui");
    }
    // No target is tracked on the TrimUI: connected headphones are its route file.
    crate::device::brick() && crate::brick_profile::standalone() && crate::audio_route::brick_route().is_none()
        && marked("/tmp/pocket-ui")
}

fn env_path(key: &str, default: &str) -> PathBuf {
    std::env::var_os(key).filter(|v| !v.is_empty()).map_or_else(|| default.into(), PathBuf::from)
}

/// PaperPlane's wanted output. It has no USB-C audio PCM, so USB never comes up here.
pub fn paperplane_target_in(ppbt_run: &Path, run: &Path, proc_asound: &Path) -> AudioTarget {
    if loopback_playing_in(ppbt_run, proc_asound) {
        return AudioTarget::Bluetooth(BtSink::Loopback);
    }
    let wanted = read_regular(&run.join("audio-route")).is_some_and(|r| r.trim() == "HDMI");
    if wanted && proc_asound.join("HDMI/pcm0p").is_dir() {
        return AudioTarget::Hdmi;
    }
    AudioTarget::Codec
}

/// PaperPlane's Bluetooth state is a few hundred bytes. Anything larger is not that file.
const SUMMARY_MAX: u64 = 4096;

/// The text of a small regular file. A link, a pipe, a folder, a larger file or other bytes than UTF-8 give None.
fn read_regular(path: &Path) -> Option<String> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(SUMMARY_MAX + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > SUMMARY_MAX {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// Whether headphones take the sound: the summary counts at least one audio stream (`audio`) and names a sound card
/// (`audio_card`) that really is the loopback. A key that comes twice makes the whole file invalid. The `volume` script
/// follows the same rule.
fn loopback_playing_in(ppbt_run: &Path, proc_asound: &Path) -> bool {
    let Some(text) = read_regular(&ppbt_run.join("summary")) else { return false };
    let mut keys = std::collections::HashMap::new();
    // Not `lines`: that would forgive a carriage return in a number.
    for (key, value) in text.split('\n').filter_map(|line| line.split_once('=')) {
        if keys.insert(key, value).is_some() {
            return false;
        }
    }
    let digits = |key: &str| keys.get(key).copied().filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()));
    let playing = digits("audio").is_some_and(|n| n.bytes().any(|b| b != b'0'));
    let Some(card) = digits("audio_card").filter(|c| c.len() <= 2) else { return false };
    playing && read_regular(&proc_asound.join(format!("card{card}/id"))).is_some_and(|id| id.strip_suffix('\n').unwrap_or(&id) == "Loopback")
}

/// Has the host's `volume` script apply the saved level to the output that is wanted now, without blocking.
pub fn sync_volume_async() {
    if crate::paperplane::host() {
        // "restore" would lift a mute.
        crate::baseos::run_volume_async("jack");
    } else {
        crate::baseos::sync_volume_async();
    }
}

/// Buttons on PaperPlane's headphones change the relay's level behind the back of `volume`. Called with every look at
/// the route: when the level is not the one `volume` last left there, `volume` runs and takes it over. One run for each
/// new level, so a script that fails is not started again and again.
pub fn follow_headphone_buttons(target: &AudioTarget) {
    static ASKED: Mutex<Option<Option<u8>>> = Mutex::new(None);
    if *target != AudioTarget::Bluetooth(BtSink::Loopback) {
        return;
    }
    let level = |path: PathBuf| read_regular(&path).and_then(|v| v.trim().parse::<u8>().ok());
    let relay = level(env_path("PPBT_AUDIO_RUN", "/run/ppbt-audio").join("volume"));
    let ours = level(env_path("XDG_RUNTIME_DIR", "/run/pocket-ui").join("bt-volume-level"));
    let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    if relay.is_some() && relay == ours {
        *asked = None;
    } else if *asked != Some(relay) {
        *asked = Some(relay);
        sync_volume_async();
    }
}

/// A PaperPlane system made of files, for the tests of every module that follows the output.
#[cfg(all(test, target_os = "linux"))]
pub(crate) mod testing {
    use std::path::PathBuf;

    pub(crate) struct PaperPlane(PathBuf);

    /// Runs the current test's `check` in a process of its own, where the host is PaperPlane with these files.
    pub(crate) fn on_paperplane(check: impl FnOnce(&PaperPlane)) {
        const CHILD: &str = "POCKETUI_TEST_PAPERPLANE_SOUND";
        if let Some(dir) = std::env::var_os(CHILD) {
            return check(&PaperPlane(dir.into()));
        }
        let dir = crate::testutil::TestDir::new("paperplane-sound");
        for sub in ["ppbt", "relay", "run", "state", "asound/card0", "asound/card2"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        std::fs::write(dir.join("asound/card0/id"), "Codec\n").unwrap();
        std::fs::write(dir.join("asound/card2/id"), "Loopback\n").unwrap();
        std::fs::write(dir.join("volume.sh"), "#!/bin/sh\necho \"$1\" >>\"${0%/*}/volume.log\"\n").unwrap();
        std::fs::set_permissions(dir.join("volume.sh"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let thread = std::thread::current();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", thread.name().unwrap(), "--nocapture"])
            .env(CHILD, &*dir)
            .env("POCKETUI_HOST", "paperplane")
            .env("PPBT_RUN", dir.join("ppbt"))
            .env("PPBT_AUDIO_RUN", dir.join("relay"))
            .env("BRICK_RUN", dir.join("run"))
            .env("XDG_RUNTIME_DIR", dir.join("run"))
            .env("BRICK_STATE", dir.join("state"))
            .env("POCKETUI_PROC_ASOUND", dir.join("asound"))
            .env("BASEOS_VOLUME_CMD", dir.join("volume.sh"))
            .env_remove("POCKET_CORE_ALSA_DEVICE")
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && log.contains("1 passed"), "{log}{}", String::from_utf8_lossy(&out.stderr));
    }

    impl PaperPlane {
        /// Headphones start or stop playing. The card stays named after they disconnect, as on the real system.
        pub(crate) fn headphones(&self, on: bool) {
            std::fs::write(self.0.join("new"), format!("gen=1\nbt=on\nop_reason=\naudio={}\naudio_card=2\n", u8::from(on))).unwrap();
            std::fs::rename(self.0.join("new"), self.0.join("ppbt/summary")).unwrap();
        }

        pub(crate) fn tv(&self, on: bool) {
            std::fs::create_dir_all(self.0.join("asound/HDMI/pcm0p")).unwrap();
            std::fs::write(self.0.join("run/audio-route"), if on { "HDMI\n" } else { "Codec\n" }).unwrap();
        }

        /// A file below `state`, `run` or `relay`; None removes it.
        pub(crate) fn put(&self, path: &str, text: Option<&str>) {
            match text {
                Some(text) => std::fs::write(self.0.join(path), text).unwrap(),
                None => { let _ = std::fs::remove_file(self.0.join(path)); }
            }
        }

        /// What the `volume` script was asked so far, once it was asked `calls` times (it runs on a thread).
        pub(crate) fn volume_calls(&self, calls: usize) -> Vec<String> {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let log = std::fs::read_to_string(self.0.join("volume.log")).unwrap_or_default();
                if log.lines().count() >= calls || std::time::Instant::now() > until {
                    return log.lines().map(str::to_string).collect();
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::testing::on_paperplane;
    use super::*;
    use crate::testutil::TestDir;

    const LOOPBACK: AudioTarget = AudioTarget::Bluetooth(BtSink::Loopback);

    #[test]
    fn a_silent_codec_counts_only_where_its_volume_script_marks_it_and_it_plays() {
        let dir = TestDir::new("codec-silent");
        crate::paperplane::check_hosts_with(
            |cmd, host| {
                cmd.env("BRICK_RUN", dir.join(host));
            },
            |host| {
                let run = PathBuf::from(std::env::var_os("BRICK_RUN").unwrap());
                std::fs::create_dir_all(&run).unwrap();
                assert!(!codec_may_stand(), "no mark");
                std::fs::write(run.join("codec-silent"), "").unwrap();
                assert_eq!(codec_may_stand(), matches!(host, "paperplane" | "brick-card"), "{host}");
                if host == "brick-card" {
                    std::fs::write(run.join("bt-audio"), "AA:BB:CC:DD:EE:FF\n").unwrap();
                    assert!(!codec_may_stand(), "headphones take the sound, and their link has its own clock");
                }
            },
        );
    }

    #[test]
    fn only_a_valid_summary_sends_the_sound_to_the_headphones() {
        let dir = TestDir::new("ppbt-summary");
        let (ppbt, run, asound) = (dir.join("ppbt"), dir.join("run"), dir.join("asound"));
        for sub in [&ppbt, &run] {
            std::fs::create_dir_all(sub).unwrap();
        }
        for (card, id) in [("card1", "Codec\n"), ("card2", "Loopback\n"), ("card3", "Loopback2\n"), ("card4", " Loopback\n"), ("card5", "Loopback\n\n"), ("card12", "Loopback\n")] {
            std::fs::create_dir_all(asound.join(card)).unwrap();
            std::fs::write(asound.join(card).join("id"), id).unwrap();
        }
        // Even a folder of that name must not make up for a bad number.
        let bad_cards = ["", "3x", "-1", "+2", "1 2", "2 ", "2\r", "002"];
        for card in bad_cards {
            std::fs::create_dir_all(asound.join(format!("card{card}"))).unwrap();
            std::fs::write(asound.join(format!("card{card}/id")), "Loopback\n").unwrap();
        }
        // What stays behind after the headphones disconnect must not count.
        std::fs::write(ppbt.join("audio_card"), "2\n").unwrap();
        let target = |text: &[u8]| {
            std::fs::write(ppbt.join("summary"), text).unwrap();
            paperplane_target_in(&ppbt, &run, &asound)
        };
        let summary = |audio: &str, card: &str| format!("gen=12\nbt=on\nop_reason=\nconnected_name_hex=4275\naudio={audio}\naudio_card={card}\n");
        assert_eq!(paperplane_target_in(&ppbt, &run, &asound), AudioTarget::Codec, "no summary");
        for (audio, card) in [("1", "2"), ("2", "2"), ("10", "12"), ("99999999999999999999999", "2")] {
            assert_eq!(target(summary(audio, card).as_bytes()), LOOPBACK, "audio={audio} audio_card={card}");
        }
        for audio in ["0", "00", "-1", "+1", "", " 1", "1 ", "1x", "1\r", "\u{661}"] {
            assert_eq!(target(summary(audio, "2").as_bytes()), AudioTarget::Codec, "audio={audio:?}");
        }
        for card in bad_cards.into_iter().chain(["1", "3", "4", "5", "9", "/../card2"]) {
            assert_eq!(target(summary("1", card).as_bytes()), AudioTarget::Codec, "audio_card={card:?}");
        }
        let good = summary("1", "2");
        for text in ["", "\n", "audio=1\n", "audio_card=2\n"] {
            assert_eq!(target(text.as_bytes()), AudioTarget::Codec, "{text:?}");
        }
        for twice in ["audio=1", "audio_card=2", "bt=on"] {
            assert_eq!(target(format!("{good}{twice}\n").as_bytes()), AudioTarget::Codec, "{twice} twice");
        }
        let padded = |size: usize| format!("{good}name={}\n", "a".repeat(size - good.len() - 6));
        assert_eq!(target(padded(4096).as_bytes()), LOOPBACK);
        assert_eq!(target(padded(4097).as_bytes()), AudioTarget::Codec, "larger than 4 KB");
        assert_eq!(target(&[good.as_bytes(), b"name=\xff\n"].concat()), AudioTarget::Codec);

        std::fs::write(dir.join("elsewhere"), &good).unwrap();
        std::fs::remove_file(ppbt.join("summary")).unwrap();
        std::os::unix::fs::symlink(dir.join("elsewhere"), ppbt.join("summary")).unwrap();
        assert_eq!(paperplane_target_in(&ppbt, &run, &asound), AudioTarget::Codec, "a link");
        std::fs::remove_file(ppbt.join("summary")).unwrap();
        std::fs::create_dir(ppbt.join("summary")).unwrap();
        assert_eq!(paperplane_target_in(&ppbt, &run, &asound), AudioTarget::Codec, "a folder");
    }

    #[test]
    fn paperplane_puts_headphones_before_the_tv_and_needs_its_card() {
        on_paperplane(|pp| {
            assert_eq!(active_target(), Some(AudioTarget::Codec));
            pp.put("run/audio-route", Some("HDMI\n"));
            assert_eq!(active_target(), Some(AudioTarget::Codec), "the TV's sound card is not there yet");
            pp.tv(true);
            assert_eq!(active_target(), Some(AudioTarget::Hdmi));
            pp.headphones(true);
            assert_eq!(active_target(), Some(LOOPBACK));
            pp.headphones(false);
            assert_eq!(active_target(), Some(AudioTarget::Hdmi));
            pp.tv(false);
            assert_eq!(active_target(), Some(AudioTarget::Codec), "the card stays after the cable is gone");
        });
    }

    #[test]
    fn route_keys_name_every_target_and_read_back() {
        let mac = "AA:BB:CC:DD:EE:FF";
        for (target, key, sync) in [
            (AudioTarget::Bluetooth(BtSink::BlueAlsa(mac.into())), "bt:AA:BB:CC:DD:EE:FF", false),
            (LOOPBACK, "bt:loopback", true),
            (AudioTarget::Hdmi, "hdmi", false),
            (AudioTarget::Usb { card: 3, device: 0 }, "usb:3:0", true),
            (AudioTarget::Codec, "codec", false),
        ] {
            assert_eq!(target.route_key(), key);
            assert_eq!(target.needs_volume_sync(), sync, "{key}");
            assert_eq!(AudioTarget::from_route_key(key), Some(target));
        }
        for key in ["", "speaker", "usb:3", "usb:x:0", "usb:3:"] {
            assert_eq!(AudioTarget::from_route_key(key), None, "{key:?}");
        }
    }

    #[test]
    fn buttons_on_the_headphones_reach_the_saved_volume_once_per_step() {
        on_paperplane(|pp| {
            pp.headphones(true);
            pp.put("relay/volume", Some("12\n"));
            pp.put("run/bt-volume-level", Some("12\n"));
            for _ in 0..3 {
                follow_headphone_buttons(&LOOPBACK);
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            assert!(pp.volume_calls(0).is_empty(), "our own level is not a button");
            pp.put("relay/volume", Some("14\n"));
            follow_headphone_buttons(&AudioTarget::Codec);
            for _ in 0..3 {
                follow_headphone_buttons(&LOOPBACK);
                std::thread::sleep(std::time::Duration::from_millis(60));
            }
            assert_eq!(pp.volume_calls(1), ["jack"]);
            pp.put("relay/volume", Some("15\n"));
            follow_headphone_buttons(&LOOPBACK);
            assert_eq!(pp.volume_calls(2), ["jack", "jack"]);
        });
    }
}
