//! Android packaging, manifest, emulator visibility, signing-key, and legacy-state migration tests.

mod resources {
    fn xml_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                xml_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "xml") {
                out.push(path);
            }
        }
    }

    #[test]
    fn every_android_resource_and_the_manifest_are_well_formed_xml() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("android");
        let mut files = vec![root.join("AndroidManifest.xml")];
        xml_files(&root.join("res"), &mut files);
        assert!(files.len() > 3, "{files:?}");
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            if let Err(e) = roxmltree::Document::parse(&text) {
                panic!("{} is not well-formed XML: {e}", file.display());
            }
        }
    }

    #[test]
    fn the_start_shows_the_boot_screens_picture_not_the_app_icon() {
        let v31 = include_str!("../android/res/values-v31/styles.xml");
        let pocket = &v31[v31.find("name=\"PocketTheme\"").unwrap()..];
        let pocket = &pocket[..pocket.find("</style>").unwrap()];
        assert!(pocket.contains("windowSplashScreenAnimatedIcon\">@drawable/splash_mark"), "{pocket}");
        assert!(pocket.contains("windowSplashScreenBackground\">#000000"), "{pocket}");
        let before = include_str!("../android/res/values/styles.xml");
        assert!(before.contains("@drawable/splash_window"), "before Android 12 the window's background shows it");
    }

    /// Android TV and Google TV list only apps with a LEANBACK_LAUNCHER entry and a banner, and Google Play offers an APK to a
    /// TV only when nothing it asks for is a TV's lack (a touch screen). The entry is the launcher alias `.PocketActivity` of
    /// the Handheld view (`HandheldActivity`).
    #[test]
    fn a_tv_lists_the_app_with_its_banner_and_asks_for_no_touch_screen() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("android");
        let text = std::fs::read_to_string(root.join("AndroidManifest.xml")).unwrap();
        let doc = roxmltree::Document::parse(&text).unwrap();
        let android = "http://schemas.android.com/apk/res/android";
        let attr = |n: roxmltree::Node, name: &str| n.attribute((android, name)).unwrap_or("").to_string();
        let not_required: Vec<String> = doc.descendants().filter(|n| n.has_tag_name("uses-feature") && attr(*n, "required") == "false").map(|n| attr(n, "name")).collect();
        for feature in ["android.hardware.touchscreen", "android.software.leanback", "android.hardware.gamepad"] {
            assert!(not_required.iter().any(|f| f == feature), "{feature} must be required=\"false\": {not_required:?}");
        }
        let app = doc.descendants().find(|n| n.has_tag_name("application")).unwrap();
        assert_eq!(attr(app, "banner"), "@drawable/tv_banner");
        let banner = std::fs::read(root.join("res/drawable-xhdpi/tv_banner.png")).unwrap();
        assert_eq!(&banner[..8], b"\x89PNG\r\n\x1a\n");
        let (w, h) = (u32::from_be_bytes(banner[16..20].try_into().unwrap()), u32::from_be_bytes(banner[20..24].try_into().unwrap()));
        assert_eq!((w, h), (320, 180), "Android TV's banner size at xhdpi");
        let leanback: Vec<String> = doc
            .descendants()
            .filter(|n| n.has_tag_name("category") && attr(*n, "name") == "android.intent.category.LEANBACK_LAUNCHER")
            .filter_map(|n| n.ancestors().find(|a| a.has_tag_name("activity") || a.has_tag_name("activity-alias")))
            .map(|a| format!("{} -> {}", attr(a, "name"), attr(a, "targetActivity")))
            .collect();
        assert_eq!(leanback, [".PocketActivity -> .HandheldActivity"], "the launcher entry, an alias of the Handheld view");
    }
}

mod emulator_apps {
    //! Android 11+ hides external emulator packages unless listed in the manifest's `<queries>` block, and the pause overlay
    //! only attaches to packages listed in `EmulatorKeys.APPS`.

    const INTENTS: &str = include_str!("../android/java/xyz/pocketui/app/EmulatorIntents.java");
    const KEYS: &str = include_str!("../android/java/xyz/pocketui/app/EmulatorKeys.java");
    const MANIFEST: &str = include_str!("../android/AndroidManifest.xml");

    fn recipes(profile: &str) -> Vec<String> {
        let start = INTENTS.find(&format!("case \"{profile}\": return")).unwrap_or_else(|| panic!("no recipes for {profile}"));
        let body = &INTENTS[start..];
        let body = &body[..body.find("};").expect("end of the recipes")];
        body.split("{\"").skip(1).map(|r| r.split('"').next().unwrap().to_string()).collect()
    }

    fn all_packages() -> Vec<String> {
        let start = INTENTS.find("private static String[][] apps(").expect("apps()");
        let body = &INTENTS[start..];
        let body = &body[..body.find("default: return").expect("end of apps()")];
        let mut out: Vec<String> = body.split("{\"").skip(1).filter_map(|r| r.split_once("\", ").map(|(p, _)| p.to_string())).collect();
        out.sort();
        out.dedup();
        out
    }

    #[test]
    fn both_armsx2_builds_start_ps2_games_before_nethersx2() {
        let ps2 = recipes("ps2");
        let at = |p: &str| ps2.iter().position(|x| x == p).unwrap_or_else(|| panic!("{p} doesn't start PS2 games: {ps2:?}"));
        let (github, play, nether) = (at("com.armsx2"), at("come.nanodata.armsx2"), at("xyz.aethersx2.android"));
        assert!(github < nether && play < nether, "an ARMSX2 is tried before NetherSX2: {ps2:?}");
    }

    #[test]
    fn n64_recipes_list_gopher64_joey64_m64plus_and_retroarch_compatibility() {
        let n64 = recipes("n64");
        assert_eq!(
            n64,
            [
                "io.github.gopher64.gopher64",
                "com.joeysretro.joey64",
                "org.mupen64plusae.v3.fzurita.pro",
                "org.mupen64plusae.v3.fzurita",
                "org.mupen64plusae.v3.alpha",
                "com.retroarch.aarch64",
                "com.retroarch",
                "com.retroarch.ra32",
            ]
        );
    }

    #[test]
    fn every_emulator_app_pocket_ui_starts_is_visible_to_it_and_has_the_pause_menu() {
        let packages = all_packages();
        assert!(packages.len() >= 12, "the recipes were not read: {packages:?}");
        for p in &packages {
            assert!(MANIFEST.contains(&format!("<package android:name=\"{p}\"/>")), "{p} is missing from the manifest's <queries>: Android hides it");
            assert!(KEYS.contains(&format!("\"{p}\"")), "{p} is missing from EmulatorKeys.APPS: no pause menu over it");
        }
    }
}

mod legacy_earlier {
    //! Legacy `.earlier0` state migration tests. Real-device fixtures are kept outside the repository.

    #[test]
    #[ignore = "requires a private legacy state fixture; never ship player states in the repository"]
    fn a_real_legacy_state_survives_import_byte_for_byte() {
        use pocket_ui::{slots, timeline};
        let source = std::path::PathBuf::from(std::env::var_os("POCKETUI_LEGACY_EARLIER").expect("fixture file"));
        let root = tempfile::Builder::new().prefix("pocket-legacy-import-").tempdir().unwrap();
        let base = root.path().join("Game.with.dots");
        let old = base.with_extension("earlier0");
        std::fs::copy(&source, &old).unwrap();
        let before = std::fs::read(&old).unwrap();
        let modified = std::fs::metadata(&old).unwrap().modified().unwrap();
        let preview = slots::preview_path(&source);
        if preview.is_file() { std::fs::copy(&preview, slots::preview_path(&old)).unwrap(); }
        timeline::migrate_android(&base).unwrap();
        let entries = timeline::entries(&base);
        assert_eq!(entries.len(), 1);
        assert_eq!(std::fs::read(&entries[0].path).unwrap(), before);
        assert_eq!(pocket_ui::state_file::read(&entries[0].path).unwrap(), pocket_ui::state_file::read(&source).unwrap(), "the ordinary state reader must load the imported bytes too");
        assert_eq!(entries[0].at, modified);
        assert!(!old.exists());
        timeline::migrate_android(&base).unwrap();
        assert_eq!(timeline::entries(&base), entries);
        if preview.is_file() { assert_eq!(std::fs::read(slots::preview_path(&entries[0].path)).unwrap(), std::fs::read(preview).unwrap()); }
    }

    #[test]
    fn an_orphan_destination_preview_cannot_consume_the_legacy_state_or_picture() {
        use pocket_ui::{slots, timeline};
        let root = tempfile::Builder::new().prefix("pocket-legacy-orphan-").tempdir().unwrap();
        let base = root.path().join("Game");
        let old = base.with_extension("earlier0");
        let destination = timeline::path(&base, timeline::Name { kind: timeline::Kind::Every, n: 1 });
        let old_preview = slots::preview_path(&old);
        let orphan = slots::preview_path(&destination);
        std::fs::write(&old, b"legacy state").unwrap();
        std::fs::write(&old_preview, b"legacy picture").unwrap();
        std::fs::write(&orphan, b"unrelated picture").unwrap();
        timeline::migrate_android(&base).unwrap();
        assert!(old.is_file(), "a preview collision must leave the legacy moment alone");
        assert_eq!(std::fs::read(old).unwrap(), b"legacy state");
        assert_eq!(std::fs::read(old_preview).unwrap(), b"legacy picture");
        assert_eq!(std::fs::read(orphan).unwrap(), b"unrelated picture");
        assert!(!destination.exists());
    }
}

mod version_and_packaging {
    //! Manifest versionCode derivation, package identity, home launcher declaration, signing key guard, and save retention.

    #[test]
    fn the_manifest_code_is_derived_from_its_name() {
        let manifest = std::fs::read_to_string(format!("{}/android/AndroidManifest.xml", std::env::var("CARGO_MANIFEST_DIR").unwrap())).unwrap();
        let attr = |key: &str| manifest.split(&format!("android:{key}=\"")).nth(1).and_then(|r| r.split('"').next()).unwrap_or_default().to_string();
        let (name, code) = (attr("versionName"), attr("versionCode").parse::<u64>().expect("versionCode"));
        let (version, build) = name.split_once("-android.").expect("versionName is <version>-android.<build>");
        let parts: Vec<u64> = version.split('.').map(|n| n.parse().expect("number")).collect();
        let build: u64 = build.parse().expect("build number");
        assert!(parts.len() == 3 && (1..100).contains(&build), "{name}");
        assert_eq!(code, parts[0] * 1_000_000 + parts[1] * 10_000 + parts[2] * 100 + build, "versionCode of {name}; run scripts/android/build-apk.sh or fix by hand");
    }

    #[test]
    fn the_package_name_is_the_same_in_the_manifest_the_java_classes_and_the_native_names() {
        const PACKAGE: &str = "xyz.pocketui.app";
        let root = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        let manifest = std::fs::read_to_string(format!("{root}/android/AndroidManifest.xml")).unwrap();
        assert!(manifest.contains(&format!("package=\"{PACKAGE}\"")), "AndroidManifest.xml names another package");
        let folder = format!("{root}/android/java/{}", PACKAGE.replace('.', "/"));
        let classes: Vec<_> = std::fs::read_dir(&folder).unwrap_or_else(|e| panic!("{folder}: {e}")).flatten().map(|e| e.path()).collect();
        assert!(classes.len() >= 2, "the Java classes live in {folder}");
        for class in &classes {
            let text = std::fs::read_to_string(class).unwrap();
            assert!(text.starts_with(&format!("package {PACKAGE};")), "{} declares another package", class.display());
        }
        let mut others = Vec::new();
        fn java_files(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() { java_files(&path, found) } else { found.push(path) }
            }
        }
        java_files(std::path::Path::new(&format!("{root}/android/java")), &mut others);
        let vendored = format!("{root}/android/java/moe/shizuku/");
        others.retain(|p| !p.to_string_lossy().starts_with(&vendored));
        assert_eq!(others.len(), classes.len(), "Java files outside {folder}: {others:?}");
        let mangled = format!("Java_{}_", PACKAGE.replace('.', "_"));
        let mut natives = 0;
        for file in ["android/handheld/app_android.rs", "android/player/src/player.rs"] {
            let text = std::fs::read_to_string(format!("{root}/{file}")).unwrap();
            for name in text.split("extern \"system\" fn ").skip(1).map(|rest| rest.split('(').next().unwrap_or_default()) {
                assert!(name.starts_with(&mangled), "{file}: {name} is not a function of {PACKAGE}");
                natives += 1;
            }
        }
        assert!(natives >= 10, "the native functions of both Activities were found ({natives})");
        let script = std::fs::read_to_string(format!("{root}/scripts/android/build-apk.sh")).unwrap();
        assert!(script.contains(&format!("android/java/{}/*.java", PACKAGE.replace('.', "/"))), "build-apk.sh compiles another folder");
    }

    #[test]
    fn the_launcher_is_offered_as_home_screen_and_the_player_is_not() {
        let manifest = std::fs::read_to_string(format!("{}/android/AndroidManifest.xml", std::env::var("CARGO_MANIFEST_DIR").unwrap())).unwrap();
        let activity = |name: &str| {
            let start = manifest.find(&format!("android:name=\"{name}\"")).unwrap_or_else(|| panic!("{name}"));
            let rest = &manifest[start..];
            rest[..rest.find("</activity>").or_else(|| rest.find("/>")).unwrap()].to_string()
        };
        let start = manifest.find("<activity-alias android:name=\".PocketActivity\"").expect("the old launcher name is an alias");
        let launcher = &manifest[start..start + manifest[start..].find("</activity-alias>").unwrap()];
        assert!(launcher.contains("android:targetActivity=\".HandheldActivity\""), "the alias opens the view");
        assert!(start > manifest.find("android:name=\".HandheldActivity\"").unwrap(), "an alias comes after its target");
        let home = launcher.split("<intent-filter>").find(|f| f.contains("category.HOME")).expect("the launcher entry has a HOME filter");
        assert!(home.contains("action.MAIN") && home.contains("category.DEFAULT"), "Android lists a home only with MAIN and DEFAULT");
        assert!(launcher.contains("category.LAUNCHER"), "the app icon stays");
        assert!(activity(".HandheldActivity").contains("singleTask"), "one view instance, also as home");
        assert!(!activity(".PlayerActivity").contains("category.HOME"));
    }

    #[test]
    fn build_apk_stops_without_a_signing_key_unless_a_new_one_is_asked_for() {
        let root = env!("CARGO_MANIFEST_DIR");
        let manifest_before = std::fs::read_to_string(format!("{root}/android/AndroidManifest.xml")).unwrap();
        let run = |dir: &std::path::Path, allow: bool| {
            let mut cmd = std::process::Command::new("bash");
            cmd.arg(format!("{root}/scripts/android/build-apk.sh")).env("ANDROID_SIGNING_DIR", dir).env("ANDROID_BUILD_KEY_CHECK_ONLY", "1").env_remove("ANDROID_ALLOW_NEW_KEY");
            if allow {
                cmd.env("ANDROID_ALLOW_NEW_KEY", "1");
            }
            cmd.output().unwrap()
        };
        let none_dir = tempfile::Builder::new().prefix("pocket-no-key-").tempdir().unwrap();
        let none = none_dir.path().to_path_buf();
        let out = run(&none, false);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "a missing key must stop the build:\n{err}");
        assert!(err.contains("no signing key") && err.contains("ANDROID_SIGNING_DIR") && err.contains("ANDROID_ALLOW_NEW_KEY=1"), "the message says what to do:\n{err}");
        assert_eq!(std::fs::read_dir(&none).unwrap().count(), 0, "nothing is made in the key folder");
        assert!(!run(&none.join("missing"), false).status.success());
        std::fs::write(none.join("release.jks"), b"").unwrap();
        std::fs::write(none.join("store-password"), b"").unwrap();
        let out = run(&none, false);
        assert!(out.status.success(), "a folder with its own key is not stopped:\n{}", String::from_utf8_lossy(&out.stderr));
        let fresh_dir = tempfile::Builder::new().prefix("pocket-new-key-").tempdir().unwrap();
        let fresh = fresh_dir.path().to_path_buf();
        assert!(run(&fresh, true).status.success(), "ANDROID_ALLOW_NEW_KEY=1 lets a throwaway key be made");
        assert_eq!(std::fs::read_to_string(format!("{root}/android/AndroidManifest.xml")).unwrap(), manifest_before, "the key check comes before the version rewrite");
    }

    #[test]
    fn build_apk_derives_monotonic_codes_for_prereleases_and_four_part_versions() {
        let root = env!("CARGO_MANIFEST_DIR");
        let manifest_before = std::fs::read_to_string(format!("{root}/android/AndroidManifest.xml")).unwrap();
        let run = |ver: &str, build: Option<&str>| {
            let mut cmd = std::process::Command::new("bash");
            cmd.arg(format!("{root}/scripts/android/build-apk.sh"))
                .env("ANDROID_ALLOW_NEW_KEY", "1")
                .env("ANDROID_VERSION_DRY_RUN", "1")
                .env("ANDROID_VERSION", ver)
                .env_remove("ANDROID_QA_VERSION")
                .env_remove("ANDROID_BUILD");
            if let Some(b) = build {
                cmd.env("ANDROID_BUILD", b);
            }
            cmd.output().unwrap()
        };
        let mut prev_code = 0u64;
        for (ver, build, want_name, want_code) in [
            ("0.11.0", None, "0.11.0-android.1", 110_001u64),
            ("0.11.0", Some("20"), "0.11.0-android.20", 110_020),
            ("0.11.0.1", None, "0.11.0.1-android.1", 110_021),
            ("0.11.0.1", Some("2"), "0.11.0.1-android.2", 110_022),
            ("0.11.1-beta.1", None, "0.11.1-beta.1-android.1", 110_051),
            ("0.11.1-beta.1", Some("2"), "0.11.1-beta.1-android.2", 110_052),
            ("0.11.1-beta.2", None, "0.11.1-beta.2-android.1", 110_054),
            ("0.11.1-beta.10", None, "0.11.1-beta.10-android.1", 110_078),
            ("0.11.1-rc.1", None, "0.11.1-rc.1-android.1", 110_081),
            ("0.11.1-rc.2", None, "0.11.1-rc.2-android.1", 110_084),
            ("0.11.1", None, "0.11.1-android.1", 110_101),
            ("0.12.0-beta.1", None, "0.12.0-beta.1-android.1", 119_951),
            ("0.12.0", None, "0.12.0-android.1", 120_001),
        ] {
            let out = run(ver, build);
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "{ver} ({build:?}) failed:\n{stdout}\n{stderr}");
            let expected = format!("android manifest dry-run: {want_name} ({want_code})");
            assert!(stdout.contains(&expected), "expected {expected:?}, got:\n{stdout}");
            assert!(want_code > prev_code, "{want_name} ({want_code}) must stay strictly above {prev_code}");
            prev_code = want_code;
        }
        for bad in ["0.11", "v0.11.1", "0.11.1-alpha.1", "0.11.1-beta.0", "0.11.1-beta.11", "0.11.1-rc.7", "0.11.1+dev", "0.11.1-rc1", "0.11.0.0", "0.11.0.1.1"] {
            let out = run(bad, None);
            assert!(!out.status.success(), "malformed version {bad} must be refused");
        }
        for (ver, build) in [("0.11.0", "0"), ("0.11.0", "21"), ("0.11.0", "51"), ("0.11.0.1", "4"), ("0.11.1-beta.1", "4"), ("0.11.1-rc.1", "4")] {
            let out = run(ver, Some(build));
            assert!(!out.status.success(), "colliding or out-of-range build {ver}-android.{build} must be refused");
        }
        assert_eq!(std::fs::read_to_string(format!("{root}/android/AndroidManifest.xml")).unwrap(), manifest_before, "dry-run must never edit AndroidManifest.xml");
    }

    #[test]
    fn uninstalling_asks_whether_to_keep_the_saves() {
        let manifest = std::fs::read_to_string(format!("{}/android/AndroidManifest.xml", std::env::var("CARGO_MANIFEST_DIR").unwrap())).unwrap();
        let application = manifest.split("<application ").nth(1).and_then(|a| a.split('>').next()).expect("<application> tag");
        assert!(application.contains("android:hasFragileUserData=\"true\""), "uninstalling would delete the saves without asking");
        let manual = std::fs::read_to_string(format!("{}/docs/user/android-mvp.md", std::env::var("CARGO_MANIFEST_DIR").unwrap())).unwrap();
        assert!(manual.contains("Keep app data"), "the Android manual says what to answer when uninstalling");
    }
}
