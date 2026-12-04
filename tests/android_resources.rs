//! Every XML file aapt reads for the APK (the manifest and android/res) is well-formed. A comment with "--" in it
//! (26.11.2026: `pocket-splash --android-icon` in drawable/splash_window.xml) passed every test and only failed when the
//! APK was packed; the gate never runs aapt.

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
/// TV only when nothing it asks for is a TV's lack (a touch screen): pocket-ui was missing from a TV's apps row before
/// (docs/ANDROID-TV.md). The entry is the launcher Activity, which opens the Handheld view (`PocketActivity.fromLauncher`).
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
        .filter_map(|n| n.ancestors().find(|a| a.has_tag_name("activity")))
        .map(|a| attr(a, "name"))
        .collect();
    assert_eq!(leanback, [".PocketActivity"], "the launcher Activity, which routes to the Handheld view");
    let java = std::fs::read_to_string(root.join("java/xyz/pocketui/app/PocketActivity.java")).unwrap();
    let from = &java[java.find("private static boolean fromLauncher").unwrap()..];
    assert!(from[..from.find('}').unwrap()].contains("CATEGORY_LEANBACK_LAUNCHER"), "a TV's start opens the chosen view like any launcher's");
}
