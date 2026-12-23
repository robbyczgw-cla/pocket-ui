//! Which system runs on the card: Allium or OnionOS (both for the Miyoo Mini family). Told from the card's own files,
//! once at the start.
//!
//! - **Allium** keeps its folder `.allium/` in the card's top folder; its boot script `.tmp_update/updater` starts
//!   `alliumd`.
//! - **OnionOS** keeps its version in `.tmp_update/onionVersion/version.txt` (its installer asks for that folder) and
//!   its runtime in `.tmp_update/runtime.sh`; its boot script `.tmp_update/updater` starts that runtime. Allium has a
//!   `.tmp_update/` folder too, so that folder alone says nothing.
//! - A card with both (one system put over the other): the boot script decides, since that is what the handheld runs.
//!   When it names neither, Allium, as pocket-ui mini always assumed.
//!
//! What is Allium's alone and has no meaning on OnionOS (Settings should hide these rows there): Settings > Home screen
//! (Allium's launcher swapped for ours, `home.rs`), the Wi-Fi switch (Allium's `wifi.json` and scripts, `net.rs`), the
//! clock's time from the network (Allium's NTP setting), the sleep timer (alliumd's), Allium's theme (`theme.rs`) and
//! Settings > Allium's list. Games start the way each system starts them (`launch.rs`: Allium's game info, or
//! OnionOS's `cmd_to_run.sh`). Unknown behaves as Allium, the way pocket-ui mini worked before it knew of OnionOS.

use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Allium,
    Onion,
    /// Neither system's files (a card read on a computer, the host's simulation): treated as Allium.
    Unknown,
}

impl Os {
    pub fn name(self) -> &'static str {
        match self {
            Os::Allium => "Allium",
            Os::Onion => "OnionOS",
            Os::Unknown => "unknown",
        }
    }

    /// Allium's own settings and its game hand-over apply (Allium, or a card that names neither system).
    #[allow(dead_code)]
    pub fn is_allium(self) -> bool {
        self != Os::Onion
    }
}

/// The system on the card at `sd`.
pub fn detect(sd: &Path) -> Os {
    let allium = sd.join(".allium").is_dir();
    let tmp = sd.join(".tmp_update");
    let onion = tmp.join("onionVersion").is_dir() || tmp.join("runtime.sh").is_file();
    match (allium, onion) {
        (true, false) => Os::Allium,
        (false, true) => Os::Onion,
        (false, false) => Os::Unknown,
        (true, true) => {
            let boot = std::fs::read_to_string(tmp.join("updater")).unwrap_or_default();
            if boot.contains("runtime.sh") && !boot.contains("alliumd") {
                Os::Onion
            } else {
                Os::Allium
            }
        }
    }
}

/// The system and its version for display (e.g. "Allium v1.0.2", "OnionOS v4.3.1", or "Unknown").
pub fn label(sd: &Path) -> String {
    let os = detect(sd);
    let version = match os {
        Os::Onion => std::fs::read_to_string(sd.join(".tmp_update/onionVersion/version.txt")).ok(),
        Os::Allium => std::fs::read_to_string(sd.join(".allium/version.txt")).ok(),
        Os::Unknown => None,
    };
    let name = match os {
        Os::Unknown => "Unknown",
        _ => os.name(),
    };
    match version.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) {
        Some(v) => format!("{name} {v}"),
        None => name.to_string(),
    }
}

/// The system and its version, for the log at the start.
pub fn describe(sd: &Path) -> String {
    let os = detect(sd);
    let version = match os {
        Os::Onion => std::fs::read_to_string(sd.join(".tmp_update/onionVersion/version.txt")).ok(),
        Os::Allium => std::fs::read_to_string(sd.join(".allium/version.txt")).ok(),
        Os::Unknown => None,
    };
    let version = version.map(|v| format!(" {}", v.trim())).unwrap_or_default();
    format!("os: {}{version} on {}", os.name(), sd.display())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn card(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mini-os-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Allium's files as its release zip puts them on the card.
    fn allium(d: &Path) {
        std::fs::create_dir_all(d.join(".allium/config")).unwrap();
        std::fs::write(d.join(".allium/version.txt"), "v1.0.2\n").unwrap();
        std::fs::create_dir_all(d.join(".tmp_update/bin")).unwrap();
        std::fs::write(d.join(".tmp_update/updater"), "#!/bin/sh\nRUST_LOG=info \"$ROOT\"/.allium/bin/alliumd >\"$ROOT\"/allium.log 2>&1\n").unwrap();
        std::fs::create_dir_all(d.join("Apps")).unwrap();
    }

    /// OnionOS's files as its installer leaves them.
    fn onion(d: &Path) {
        std::fs::create_dir_all(d.join(".tmp_update/onionVersion")).unwrap();
        std::fs::write(d.join(".tmp_update/onionVersion/version.txt"), "v4.3.1").unwrap();
        std::fs::write(d.join(".tmp_update/runtime.sh"), "#!/bin/sh\n").unwrap();
        std::fs::write(d.join(".tmp_update/updater"), "#!/bin/sh\ncd /mnt/SDCARD/.tmp_update\n./runtime.sh\n").unwrap();
        std::fs::create_dir_all(d.join("App")).unwrap();
        std::fs::create_dir_all(d.join("Emu/GBA")).unwrap();
    }

    #[test]
    fn an_allium_card_is_allium() {
        let d = card("allium");
        allium(&d);
        assert_eq!(detect(&d), Os::Allium);
        assert!(detect(&d).is_allium());
        assert!(describe(&d).contains("Allium v1.0.2"), "{}", describe(&d));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The card that was taken for Allium's before: `.tmp_update/` is there, `.allium/` is not.
    #[test]
    fn an_onion_card_is_onion_not_allium() {
        let d = card("onion");
        onion(&d);
        assert_eq!(detect(&d), Os::Onion);
        assert!(!detect(&d).is_allium(), "Allium's settings and hand-over do not apply");
        assert!(describe(&d).contains("OnionOS v4.3.1"), "{}", describe(&d));
        // Only the runtime (a version file lost): still OnionOS.
        std::fs::remove_dir_all(d.join(".tmp_update/onionVersion")).unwrap();
        assert_eq!(detect(&d), Os::Onion);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Allium's own `.tmp_update/` (its boot script, programs and libraries) is no sign of OnionOS.
    #[test]
    fn allium_s_tmp_update_alone_is_not_onion() {
        let d = card("tmp");
        std::fs::create_dir_all(d.join(".tmp_update/lib")).unwrap();
        std::fs::create_dir_all(d.join(".tmp_update/script")).unwrap();
        std::fs::write(d.join(".tmp_update/updater"), "#!/bin/sh\n").unwrap();
        assert_eq!(detect(&d), Os::Unknown);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// One system over the other: the boot script says which one starts.
    #[test]
    fn with_both_the_boot_script_decides() {
        let d = card("both");
        onion(&d);
        allium(&d);
        assert_eq!(detect(&d), Os::Allium, "Allium installed over OnionOS");
        let d2 = card("both2");
        allium(&d2);
        onion(&d2);
        assert_eq!(detect(&d2), Os::Onion, "OnionOS installed over Allium");
        std::fs::remove_file(d2.join(".tmp_update/updater")).unwrap();
        assert_eq!(detect(&d2), Os::Allium, "no boot script: Allium, as before");
        std::fs::remove_dir_all(&d).unwrap();
        std::fs::remove_dir_all(&d2).unwrap();
    }

    fn shells() -> Vec<&'static str> {
        ["/usr/bin/busybox", "/bin/dash", "/bin/sh"].into_iter().filter(|s| Path::new(s).exists()).collect()
    }

    fn mode(f: &Path, m: u32) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(f, std::fs::Permissions::from_mode(m)).unwrap();
    }

    /// OnionOS starts `App/pocket-ui-mini/launch.sh` (from its own folder, as its start line does): it hands over to
    /// the one program in `Apps/pocket-ui mini.pak/`, with the app's launch.sh, config.sh and log, under each shell.
    #[test]
    fn onion_s_app_entry_starts_the_one_program() {
        let pak_src = Path::new(env!("CARGO_MANIFEST_DIR")).join("pak");
        for shell in shells() {
            let d = card(&format!("entry-{}", shell.rsplit('/').next().unwrap()));
            onion(&d);
            let pak = d.join("Apps/pocket-ui mini.pak");
            std::fs::create_dir_all(pak.join("bin")).unwrap();
            for f in ["launch.sh", "config.json"] {
                std::fs::copy(pak_src.join("app").join(f), pak.join(f)).unwrap();
            }
            std::fs::copy(pak_src.join("config-example.sh"), pak.join("config.sh")).unwrap();
            std::fs::write(pak.join("bin/pocket-mini"), "#!/bin/sh\nprintf '%s\\n' \"$(pwd)\" \"$POCKET_MINI_PAK\" \"$POCKET_MINI_APP\" >\"$POCKET_MINI_TMP/ran\"\n").unwrap();
            mode(&pak.join("bin/pocket-mini"), 0o755);
            let app = d.join("App/pocket-ui-mini");
            std::fs::create_dir_all(&app).unwrap();
            for f in ["launch.sh", "config.json", "icon.png"] {
                std::fs::copy(pak_src.join("onion").join(f), app.join(f)).unwrap();
            }
            let tmp = d.join("tmp");
            std::fs::create_dir_all(&tmp).unwrap();
            let run = || {
                let mut c = std::process::Command::new(shell);
                if shell.ends_with("busybox") {
                    c.arg("sh");
                }
                c.arg("./launch.sh")
                    .current_dir(&app)
                    .env("ALLIUM_SD_ROOT", &d)
                    .env("POCKET_MINI_TMP", &tmp)
                    .env_remove("POCKET_MINI_FROM")
                    .env_remove("POCKET_MINI_PAK")
                    .stderr(std::process::Stdio::piped())
                    .output()
                    .unwrap()
            };
            let out = run();
            assert!(out.status.success(), "{shell}: {}", String::from_utf8_lossy(&out.stderr));
            let ran = std::fs::read_to_string(tmp.join("ran")).unwrap();
            let pak_real = pak.canonicalize().unwrap();
            let lines: Vec<&str> = ran.lines().collect();
            assert_eq!(Path::new(lines[0]).canonicalize().unwrap(), pak_real, "{shell}: run from the app folder");
            assert_eq!(Path::new(lines[1]).canonicalize().unwrap(), pak_real, "{shell}: POCKET_MINI_PAK");
            assert_eq!(lines[2], "1", "{shell}");
            let log = std::fs::read_to_string(d.join(".pocket-mini/log/pocket-mini.log")).unwrap();
            assert!(log.contains("launch.sh: start 1 from OnionOS's Apps"), "{shell}: {log}");
            // Started from Allium's Apps, the line is as it always was.
            std::fs::remove_file(tmp.join("pocket-mini-starts")).unwrap();
            let st = std::process::Command::new(shell)
                .args(if shell.ends_with("busybox") { vec!["sh", "./launch.sh"] } else { vec!["./launch.sh"] })
                .current_dir(&pak)
                .env("ALLIUM_SD_ROOT", &d)
                .env("POCKET_MINI_TMP", &tmp)
                .env_remove("POCKET_MINI_FROM")
                .status()
                .unwrap();
            assert!(st.success());
            let log = std::fs::read_to_string(d.join(".pocket-mini/log/pocket-mini.log")).unwrap();
            assert!(log.contains("launch.sh: start 1 from Allium's Apps"), "{shell}: {log}");
            // The app folder gone (only the OnionOS entry left): a clear line, no start.
            std::fs::remove_dir_all(&pak).unwrap();
            std::fs::remove_file(tmp.join("ran")).unwrap();
            let out = run();
            assert!(!out.status.success(), "{shell}");
            assert!(String::from_utf8_lossy(&out.stderr).contains("unzip the whole zip"), "{shell}");
            assert!(!tmp.join("ran").exists());
            std::fs::remove_dir_all(&d).unwrap();
        }
    }

    /// OnionOS's Apps list reads `label`, `icon`, `launch` and `description` from config.json (one per line, as its
    /// app sorter reads the label); the folder name has no space (its start line `cd`s into it unquoted).
    #[test]
    fn onion_s_config_json_is_what_its_apps_list_reads() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("pak/onion");
        let text = std::fs::read_to_string(dir.join("config.json")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["label"], "pocket-ui mini");
        assert_eq!(v["launch"], "launch.sh");
        assert!(v["description"].as_str().is_some_and(|d| !d.is_empty()));
        let icon = dir.join(v["icon"].as_str().unwrap());
        let png = png::Decoder::new(std::fs::File::open(&icon).unwrap()).read_info().unwrap();
        assert_eq!((png.info().width, png.info().height), (74, 74), "the size of OnionOS's own app icons");
        assert!(text.lines().any(|l| l.trim_start().starts_with("\"label\":")));
        assert!(dir.join("launch.sh").is_file());
    }

    /// The zip make-dist.sh makes: both folders, the program once, the scripts executable.
    #[test]
    fn the_zip_holds_allium_s_app_and_onion_s_entry() {
        let d = card("zip");
        // A stand-in for the armv7 program: an ELF header `file` calls ARM EABI5.
        let mut elf = vec![0x7f, b'E', b'L', b'F', 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        elf.extend_from_slice(&[2, 0, 40, 0, 1, 0, 0, 0]);
        elf.extend_from_slice(&[0; 12]);
        elf.extend_from_slice(&0x0500_0400u32.to_le_bytes());
        elf.extend_from_slice(&[52, 0, 32, 0, 0, 0, 40, 0, 0, 0, 0, 0]);
        elf.resize(4096, 0);
        let bin = d.join("pocket-mini");
        std::fs::write(&bin, &elf).unwrap();
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("pak/make-dist.sh");
        let out = std::process::Command::new("/bin/sh").arg(&script).arg(&bin).env("DIST", d.join("dist")).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let zip = d.join("dist/pocket-ui-mini-latest.zip");
        let unzip = |arg: &str| String::from_utf8_lossy(&std::process::Command::new("unzip").arg(arg).arg(&zip).output().unwrap().stdout).into_owned();
        // `unzip -Z1`: one name a line; `unzip -Z`: the same entries with their permissions first.
        let (names, list) = (unzip("-Z1"), unzip("-Z"));
        let names: Vec<&str> = names.lines().collect();
        let has = |name: &str| list.lines().find(|l| l.ends_with(&format!(" {name}")));
        for f in [
            "Apps/pocket-ui mini.pak/bin/pocket-mini",
            "Apps/pocket-ui mini.pak/launch.sh",
            "Apps/pocket-ui mini.pak/config.json",
            "Apps/pocket-ui mini.pak/config-example.sh",
            "Apps/pocket-ui mini.pak/README.txt",
            "App/pocket-ui-mini/launch.sh",
            "App/pocket-ui-mini/config.json",
            "App/pocket-ui-mini/icon.png",
            // OnionOS gives a program the Mini v4's 752 x 560 only with this file in its folder.
            "App/pocket-ui-mini/full_resolution",
        ] {
            assert!(names.contains(&f), "{f} in\n{list}");
        }
        // The player's device settings are never in the zip: unzipped on top of an older version, they stay.
        assert!(!names.contains(&"Apps/pocket-ui mini.pak/config.sh"), "config.sh in the zip would replace the player's: {list}");
        for f in ["Apps/pocket-ui mini.pak/launch.sh", "App/pocket-ui-mini/launch.sh", "Apps/pocket-ui mini.pak/bin/pocket-mini"] {
            assert!(has(f).unwrap().starts_with("-rwx"), "{f} executable: {list}");
        }
        assert_eq!(names.iter().filter(|l| l.ends_with("/pocket-mini")).count(), 1, "one program");
        assert!(names.iter().all(|l| l.starts_with("Apps/pocket-ui mini.pak/") || l.starts_with("App/pocket-ui-mini/")), "nothing else on the card: {list}");
        let readme = std::fs::read_to_string(d.join("dist/card/Apps/pocket-ui mini.pak/README.txt")).unwrap();
        for w in ["Allium:", "OnionOS:", "Remove:", "App/pocket-ui-mini/", "config-example.sh"] {
            assert!(readme.contains(w), "README: {w}");
        }
        let onion = readme.split_once("OnionOS:").unwrap().1.split_once("Remove:").unwrap().0;
        assert!(onion.contains("App/") && onion.contains("Apps/"));
        let removal = readme.split_once("Remove:").unwrap().1.split("\n\n").next().unwrap();
        assert!(removal.contains("Start at power on back to Allium"));
        assert!(removal.contains("Keep .pocket-mini. It contains your saves, save states and settings."));
        // Unzipped on top of an older version on a card in use: the player's config.sh, settings, Recent, covers, case
        // backs and notes are byte for byte what they were; the program and the scripts are the new ones.
        let old = d.join("old-card");
        let kept: Vec<(&str, &[u8])> = vec![
            ("Apps/pocket-ui mini.pak/config.sh", b"export POCKET_MINI_ROTATE=0\nexport POCKET_MINI_KEYS=A=57,B=29\n"),
            (".pocket-mini/settings.json", br#"{"colours":"Olive","text_size":"Large","lang":"de"}"#),
            (".pocket-mini/recents.json", br#"[{"system":"gba","name":"Metroid Fusion","play_secs":4200}]"#),
            (".pocket-mini/covers/gba/Metroid Fusion.png", b"\x89PNG old cover"),
            (".pocket-mini/backs/gba/Metroid Fusion.png", b"\x89PNG old back"),
            (".pocket-mini/notes/GBA/Metroid Fusion.txt", b"boss: use the charge beam"),
            (".pocket-mini/completed.json", br#"["/mnt/SDCARD/Roms/GBA/Metroid Fusion.gba"]"#),
        ];
        for (f, b) in &kept {
            std::fs::create_dir_all(old.join(f).parent().unwrap()).unwrap();
            std::fs::write(old.join(f), b).unwrap();
        }
        std::fs::create_dir_all(old.join("Apps/pocket-ui mini.pak/bin")).unwrap();
        std::fs::write(old.join("Apps/pocket-ui mini.pak/bin/pocket-mini"), b"old program").unwrap();
        let st = std::process::Command::new("unzip").args(["-o", "-q"]).arg(&zip).arg("-d").arg(&old).status().unwrap();
        assert!(st.success(), "unzip over the old card");
        for (f, b) in &kept {
            assert_eq!(std::fs::read(old.join(f)).unwrap(), *b, "{f} kept when the new zip is unzipped on top");
        }
        assert_eq!(std::fs::read(old.join("Apps/pocket-ui mini.pak/bin/pocket-mini")).unwrap(), elf, "the new program");
        assert!(old.join("Apps/pocket-ui mini.pak/config-example.sh").is_file());
        assert!(old.join("App/pocket-ui-mini/full_resolution").is_file());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_empty_card_is_unknown_and_treated_as_allium() {
        let d = card("empty");
        assert_eq!(detect(&d), Os::Unknown);
        assert!(detect(&d).is_allium());
        assert!(describe(&d).starts_with("os: unknown"));
        assert_eq!(detect(&d.join("missing")), Os::Unknown);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
