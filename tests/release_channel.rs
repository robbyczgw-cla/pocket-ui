//! scripts/release-channel.sh with made-up artefacts and a throwaway key (docs/UPDATE-CHANNEL.md): the signed list it
//! writes, what it refuses, and `--check` against the files it names. The device side of the same list (the GitHub
//! redirect, resume, hash) is tested with a real curl and a small server in `update.rs`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use pocket_ui::update::{parse_manifest, Manifest};

#[path = "common/executable.rs"]
mod executable;

const STORE_TOOL: &str = env!("CARGO_BIN_EXE_store-tool");
const VERSION: &str = "9.9.9";

/// A scratch folder (`.0`), removed with everything in it when the `Tmp` is dropped, also when the test panics.
struct Tmp(PathBuf, #[allow(dead_code)] tempfile::TempDir);

impl Tmp {
    fn new(name: &str) -> Tmp {
        let guard = tempfile::Builder::new().prefix(&format!("pocketui-release-channel-{name}-")).tempdir().unwrap();
        Tmp(guard.path().to_path_buf(), guard)
    }
}

/// The start of a 64-bit little-endian ELF program for `machine` (183: aarch64, 62: x86-64), then `text`.
fn fake_program(machine: u16, text: &str) -> Vec<u8> {
    let mut b = vec![0x7f, b'E', b'L', b'F', 2, 1, 1, 0];
    b.resize(16, 0);
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&machine.to_le_bytes());
    b.resize(64, 0);
    b.extend_from_slice(text.as_bytes());
    b
}

/// A release-out/ folder as the build leaves it: the two programs, the install package, the image and its notes.
fn release_out(dir: &Path) -> PathBuf {
    let out = dir.join("release-out");
    std::fs::create_dir_all(out.join("bin")).unwrap();
    std::fs::write(out.join("bin/pocket-ui"), fake_program(183, &format!("pocket-ui {VERSION}"))).unwrap();
    std::fs::write(out.join("bin/pocket-core"), fake_program(183, &format!("pocket-core {VERSION}"))).unwrap();
    std::fs::write(out.join(format!("pocket-ui-{VERSION}-rocknix-install.zip")), b"PK fake install package").unwrap();
    std::fs::write(out.join(format!("pocket-ui-{VERSION}-rp-mini-v2.img.xz")), vec![7u8; 50_000]).unwrap();
    std::fs::write(out.join(format!("pocket-ui-{VERSION}-rp-mini-v2.txt")), b"notes of the image").unwrap();
    std::fs::write(out.join("NOTES.txt"), b"Faster menus.").unwrap();
    // The Ports scripts, named with spaces as the build writes them.
    std::fs::write(out.join("Install pocket-ui.sh"), b"#!/bin/sh\n# installer\n").unwrap();
    std::fs::write(out.join("Uninstall pocket-ui.sh"), b"#!/bin/sh\n# uninstaller\n").unwrap();
    out
}

/// A new key pair: the private key file (in the test's folder under /tmp) and its public half.
fn throwaway_key(dir: &Path) -> (PathBuf, [u8; 32]) {
    let key = dir.join("throwaway.key");
    let out = Command::new(STORE_TOOL).arg("keygen").arg(&key).output().unwrap();
    assert!(out.status.success());
    // "pub const PUBLIC_KEY: [u8; 32] = [0x77, 0x3e, ...];"
    let text = String::from_utf8(out.stdout).unwrap();
    let bytes: Vec<u8> = text.split("0x").skip(1).map(|h| u8::from_str_radix(&h[..2], 16).unwrap()).collect();
    (key, bytes.try_into().unwrap())
}

fn run(args: &[&str]) -> Output {
    run_env(args, &[])
}

fn run_env(args: &[&str], env: &[(&str, &str)]) -> Output {
    let root = &std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let mut cmd = Command::new("sh");
    cmd.arg(Path::new(root).join("scripts/release-channel.sh"))
        .args(args)
        .env("STORE_TOOL", STORE_TOOL)
        .env("SOURCE_DATE_EPOCH", "1761436800")
        .env_remove("POCKETUI_SIGNING_KEY")
        .env_remove("HAKUX_TEST_PIN_SHA")
        .current_dir(root);
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

fn text(out: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// Runs the script on `inp` with the throwaway key, into `<dir>/site`.
fn build(dir: &Path, inp: &Path, key: &Path, extra: &[&str]) -> (Output, PathBuf) {
    let site = dir.join("site");
    let mut args = vec!["--repo", "owner/pocket-ui", "--in", s(inp), "--out", s(&site), "--key", s(key), "--allow-foreign-key"];
    args.extend_from_slice(extra);
    (run(&args), site)
}

fn signed_list(site: &Path, public: &[u8; 32]) -> Manifest {
    let list = site.join("updates/stable/update.json");
    let json = std::fs::read(&list).unwrap();
    let sig = std::fs::read_to_string(list.with_extension("json.sig")).unwrap();
    parse_manifest(&json, &sig, public).expect("the list verifies with the key it was signed with")
}

/// Every file below `dir`, relative to it, sorted.
fn files_below(dir: &Path) -> Vec<String> {
    let (mut found, mut stack) = (Vec::new(), vec![dir.to_path_buf()]);
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            if e.path().is_dir() {
                stack.push(e.path());
            } else {
                found.push(e.path().strip_prefix(dir).unwrap().display().to_string());
            }
        }
    }
    found.sort();
    found
}

fn script(name: &str) -> PathBuf {
    Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join(name)
}

fn store_tool(args: &[&str]) {
    let out = Command::new(STORE_TOOL).args(args).output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", text(&out));
}

/// scripts/check-channel-sources.py: where a list may send devices.
fn source_policy(args: &[&str]) -> Output {
    Command::new("python3").arg("-I").arg(script("scripts/check-channel-sources.py")).args(args).output().unwrap()
}

/// One of the Python suites next to the packers, with the real store-tool. A skipped test is not a passed one.
fn python_suite(name: &str, tests: usize) {
    let out = Command::new("python3").arg("-I").arg(script(name)).env("STORE_TOOL", STORE_TOOL).output().unwrap();
    let t = text(&out);
    assert!(out.status.success(), "{t}");
    assert!(t.contains(&format!("Ran {tests} test")) && !t.contains("skipped"), "{t}");
}

fn sha(path: &Path) -> String {
    pocket_ui::store::sha256_file(path).unwrap()
}

#[test]
fn app_update_carries_the_xbox_core_and_its_source_and_licences() {
    let tmp = Tmp::new("hakux");
    let inp = release_out(&tmp.0);
    let (key, public) = throwaway_key(&tmp.0);
    let bundle = tmp.0.join("core");
    std::fs::create_dir_all(bundle.join("licenses")).unwrap();
    let core = fake_program(183, "hakuX");
    std::fs::write(bundle.join("hakux_libretro.so"), &core).unwrap();
    std::fs::write(bundle.join("licenses/COPYING"), "licence").unwrap();
    std::fs::write(bundle.join("BUILD-INFO"), "hakuX 1.3.0").unwrap();
    let core_sha = sha(&bundle.join("hakux_libretro.so"));

    // Without matching the pinned sha256 in deploy/hakux/SOURCE.txt, staging refuses the core.
    let (bad, _) = build(&tmp.0, &inp, &key, &["--hakux", s(&bundle)]);
    assert!(!bad.status.success(), "unpinned hakux core must be refused");

    let site = tmp.0.join("site-pinned");
    let out = run_env(
        &["--repo", "owner/pocket-ui", "--in", s(&inp), "--out", s(&site), "--key", s(&key), "--allow-foreign-key", "--hakux", s(&bundle)],
        &[("HAKUX_TEST_PIN_SHA", &core_sha)],
    );
    assert!(out.status.success(), "{}", text(&out));
    let manifest = signed_list(&site, &public);
    let app = manifest.app.unwrap();
    let tarball = site.join(format!("github/pocket-ui-{VERSION}-aarch64.tar.gz"));
    assert_eq!(app.sha256, sha(&tarball));
    let app_unpacked = tmp.0.join("app-unpacked");
    pocket_ui::untar::unpack(&std::fs::read(&tarball).unwrap(), &app_unpacked).unwrap();
    assert!(!app_unpacked.join("hakux").exists(), "base app OTA must not carry hakux/");

    let hakux = manifest.hakux.expect("signed hakux companion entry in update.json");
    assert!(hakux.url.starts_with("https://github.com/owner/pocket-ui/releases/download/") && hakux.mirrors.is_empty(), "{hakux:?}");
    assert!(!hakux.version.is_empty());
    let hakux_tar = site.join(format!("github/pocket-ui-hakux-{}-aarch64.tar.gz", hakux.version));
    assert_eq!(hakux.sha256, sha(&hakux_tar));
    assert_eq!(hakux.size, std::fs::metadata(&hakux_tar).unwrap().len());
    let assets = std::fs::read_to_string(site.join("github/assets.txt")).unwrap();
    assert!(assets.lines().any(|l| l.ends_with(&format!("/pocket-ui-hakux-{}-aarch64.tar.gz", hakux.version))));
    let unpacked = tmp.0.join("unpacked");
    pocket_ui::untar::unpack(&std::fs::read(&hakux_tar).unwrap(), &unpacked).unwrap();
    let staged = unpacked.join("hakux");
    assert_eq!(std::fs::read(staged.join("hakux_libretro.so")).unwrap(), core);
    for item in ["hakux_libretro.info", "licenses/COPYING", "SOURCE.txt", "BUILD-INFO", "SHA256SUMS"] {
        assert!(staged.join(item).is_file(), "{item}");
    }
    assert!(Command::new("sha256sum").args(["--check", "SHA256SUMS"]).current_dir(staged).output().unwrap().status.success());

    // Emergency: an update that needs hakuX fails as a whole without it, so its bytes are on the website too.
    let site = tmp.0.join("site-emergency");
    let out = run_env(
        &["--repo", "owner/pocket-ui", "--in", s(&inp), "--out", s(&site), "--key", s(&key), "--allow-foreign-key", "--hakux", s(&bundle), "--direct-app"],
        &[("HAKUX_TEST_PIN_SHA", &core_sha)],
    );
    assert!(out.status.success(), "{}", text(&out));
    let mirrored = signed_list(&site, &public).hakux.unwrap();
    let name = format!("pocket-ui-hakux-{}-aarch64.tar.gz", mirrored.version);
    assert_eq!(mirrored.url, hakux.url, "GitHub stays the first source");
    assert_eq!(mirrored.mirrors, [format!("https://pocketui.xyz/updates/stable/{name}")]);
    assert_eq!(sha(&site.join("updates/stable").join(&name)), mirrored.sha256);
}

#[test]
fn builds_a_signed_list_that_names_the_files_of_the_github_release() {
    let tmp = Tmp::new("build");
    let inp = release_out(&tmp.0);
    let (key, public) = throwaway_key(&tmp.0);
    let (out, site) = build(&tmp.0, &inp, &key, &[]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("WARNING: signed with a key pocket-ui does not have built in"), "{}", text(&out));

    let m = signed_list(&site, &public);
    let base = format!("https://github.com/owner/pocket-ui/releases/download/v{VERSION}");
    let app = m.app.expect("the app update");
    assert_eq!(app.version, VERSION);
    // GitHub is the only source; the website carries the signed list and nothing else.
    assert_eq!(app.url, format!("{base}/pocket-ui-{VERSION}-aarch64.tar.gz"));
    assert!(app.mirrors.is_empty() && app.preferred_sources.is_empty(), "{:?} {:?}", app.mirrors, app.preferred_sources);
    assert_eq!(files_below(&site.join("updates")), ["stable/update.json", "stable/update.json.sig"]);
    assert_eq!(app.notes, "Faster menus.", "NOTES.txt");
    let tarball = site.join(format!("github/pocket-ui-{VERSION}-aarch64.tar.gz"));
    assert_eq!(app.sha256, sha(&tarball));
    assert_eq!(app.size, std::fs::metadata(&tarball).unwrap().len());
    // What the device unpacks: exactly the three files of a release (update::install_app) and the Chinese font files
    // next to them (scripts/shipped-fonts.sh).
    let listing = Command::new("tar").arg("-tzf").arg(&tarball).output().unwrap();
    let mut names: Vec<String> = String::from_utf8_lossy(&listing.stdout).lines().map(str::to_string).collect();
    names.sort();
    assert_eq!(names, ["fonts/", "fonts/FusionPixel12-ja-CJK.otf", "fonts/FusionPixel12-zh_hans-CJK.otf", "fonts/Galmuri11-KSX1001.ttf", "fonts/NotoSansJP-Regular-CJK.otf", "fonts/NotoSansKR-Regular-KSX1001.otf", "fonts/NotoSansSC-Regular-CJK.otf", "pocket-core", "pocket-ui", "portmaster-setup.sh"]);
    // The device resolves the URL as it stands: absolute, on https.
    assert_eq!(pocket_ui::update::resolve(pocket_ui::update::DEFAULT_URL, &app.url), app.url);
    assert!(m.os.is_none(), "no system update without --os-tar");

    let image = m.sd_image.expect("the SD image");
    assert_eq!(image.url, format!("{base}/pocket-ui-{VERSION}-rp-mini-v2.img.xz"));
    assert_eq!(image.sha256, sha(&inp.join(format!("pocket-ui-{VERSION}-rp-mini-v2.img.xz"))));
    let zip = m.install_zip.expect("the install package");
    assert_eq!(zip.sha256, sha(&inp.join(format!("pocket-ui-{VERSION}-rocknix-install.zip"))));

    // Everything the GitHub release needs, listed for `gh release create`, with its checksums.
    let assets = std::fs::read_to_string(site.join("github/assets.txt")).unwrap();
    for name in ["-aarch64.tar.gz", "-rocknix-install.zip", "-rp-mini-v2.img.xz", "-rp-mini-v2.txt", "SHA256SUMS"] {
        assert!(assets.lines().any(|l| l.ends_with(name) && Path::new(l).is_file()), "{name} in {assets}");
    }
    let sums = std::fs::read_to_string(site.join("github/SHA256SUMS")).unwrap();
    assert!(sums.contains(&format!("{}  pocket-ui-{VERSION}-aarch64.tar.gz", app.sha256)), "{sums}");
    // GitHub dots the spaces of an asset's name: the scripts are listed and summed under the names it will give them.
    for name in ["Install.pocket-ui.sh", "Uninstall.pocket-ui.sh"] {
        assert!(assets.lines().any(|l| l.ends_with(&format!("/{name}")) && Path::new(l).is_file()), "{name} in {assets}");
        assert!(sums.lines().any(|l| l.ends_with(&format!("  {name}"))), "{name} in {sums}");
    }
    assert!(!sums.contains(" pocket-ui.sh") && !sums.contains("  Install pocket"), "no name with a space: {sums}");
    let next = std::fs::read_to_string(site.join("NEXT-STEPS.txt")).unwrap();
    assert!(next.contains(&format!("gh release create v{VERSION} --repo owner/pocket-ui")), "{next}");
    assert!(next.contains("--check"), "{next}");

    // The headers that keep the list from being cached stale, as JSON Vercel takes.
    let headers: serde_json::Value = serde_json::from_slice(&std::fs::read(site.join("vercel-headers.json")).unwrap()).unwrap();
    let rule = &headers["headers"][0];
    assert_eq!(rule["source"], "/updates/(.*)");
    assert!(rule["headers"].as_array().unwrap().iter().any(|h| h["key"] == "Cache-Control" && h["value"].as_str().unwrap().contains("no-cache")));

    // The private key never lands in the folder that is deployed or uploaded.
    let secret = std::fs::read(&key).unwrap();
    let mut stack = vec![site.clone()];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                let data = std::fs::read(&p).unwrap();
                assert!(!data.windows(32).any(|w| w == secret.as_slice()), "{} holds the private key", p.display());
            }
        }
    }

    // The same artefacts give the same tarball, so a rebuilt list does not change its hash.
    let first = app.sha256.clone();
    let (again, site) = build(&tmp.0, &inp, &key, &[]);
    assert!(again.status.success(), "{}", text(&again));
    assert_eq!(signed_list(&site, &public).app.unwrap().sha256, first);
}

#[test]
fn refuses_a_key_whose_public_half_pocket_ui_does_not_have() {
    let tmp = Tmp::new("foreign");
    let inp = release_out(&tmp.0);
    let (key, _) = throwaway_key(&tmp.0);
    let site = tmp.0.join("site");
    let out = run(&["--repo", "owner/pocket-ui", "--in", s(&inp), "--out", s(&site), "--key", s(&key)]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(text(&out).contains("PUBLIC_KEY"), "{}", text(&out));
    assert!(!site.exists(), "nothing written");

    let out = run(&["--repo", "owner/pocket-ui", "--in", s(&inp), "--out", s(&site), "--key", s(&tmp.0.join("none.key"))]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out).contains("no signing key"), "{}", text(&out));
    let out = run(&["--in", s(&inp), "--out", s(&site), "--key", s(&key)]);
    assert_eq!(out.status.code(), Some(2), "no --repo: {}", text(&out));
}

#[test]
fn refuses_programs_of_another_architecture_or_version() {
    let tmp = Tmp::new("programs");
    let inp = release_out(&tmp.0);
    let (key, _) = throwaway_key(&tmp.0);
    std::fs::write(inp.join("bin/pocket-core"), fake_program(62, &format!("pocket-core {VERSION}"))).unwrap();
    let (out, _) = build(&tmp.0, &inp, &key, &[]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out).contains("not an aarch64 program"), "{}", text(&out));

    std::fs::write(inp.join("bin/pocket-core"), fake_program(183, "pocket-core 9.9.8")).unwrap();
    let (out, _) = build(&tmp.0, &inp, &key, &[]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out).contains("does not carry version 9.9.9"), "{}", text(&out));

    std::fs::write(inp.join("bin/pocket-core"), b"#!/bin/sh\necho pocket-core 9.9.9\n").unwrap();
    let (out, _) = build(&tmp.0, &inp, &key, &[]);
    assert!(text(&out).contains("not a 64-bit little-endian ELF"), "{}", text(&out));
}

#[test]
fn refuses_a_file_github_releases_would_not_take_and_plain_http() {
    let tmp = Tmp::new("limits");
    let inp = release_out(&tmp.0);
    let (key, _) = throwaway_key(&tmp.0);
    // 2 GiB without writing them: a sparse file, refused before anything reads it.
    let img = std::fs::OpenOptions::new().write(true).open(inp.join(format!("pocket-ui-{VERSION}-rp-mini-v2.img.xz"))).unwrap();
    img.set_len(2 * 1024 * 1024 * 1024).unwrap();
    let (out, _) = build(&tmp.0, &inp, &key, &[]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out).contains("under 2 GiB"), "{}", text(&out));

    let (out, _) = build(&tmp.0, &inp, &key, &["--base-url", "http://mirror.example/v9.9.9"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out).contains("must be on https"), "{}", text(&out));
}

#[test]
fn carries_the_system_update_of_the_live_list_over() {
    let tmp = Tmp::new("previous");
    let inp = release_out(&tmp.0);
    let (key, public) = throwaway_key(&tmp.0);
    let live = tmp.0.join("live/update.json");
    std::fs::create_dir_all(live.parent().unwrap()).unwrap();
    let os_tar = tmp.0.join("live/SYSTEM-20261101.tar");
    std::fs::write(&os_tar, b"a system update").unwrap();
    let url = "https://github.com/owner/pocket-ui/releases/download/v9.9.8/SYSTEM-20261101.tar";
    let made = Command::new(STORE_TOOL).args(["update", s(&key), s(&live), "os", "20261101", s(&os_tar), url]).output().unwrap();
    assert!(made.status.success());

    let (out, site) = build(&tmp.0, &inp, &key, &["--previous", s(&live)]);
    assert!(out.status.success(), "{}", text(&out));
    let m = signed_list(&site, &public);
    assert_eq!(m.os.expect("carried over").url, url);
    assert_eq!(m.app.unwrap().version, VERSION, "the app entry is the new one");

    // A live list that was changed after signing is not built upon.
    let mut json = std::fs::read(&live).unwrap();
    json.extend_from_slice(b" ");
    std::fs::write(&live, json).unwrap();
    let (out, _) = build(&tmp.0, &inp, &key, &["--previous", s(&live)]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out).contains("not signed by the expected key"), "{}", text(&out));
}

#[test]
fn check_downloads_every_file_and_finds_a_missing_or_changed_one() {
    let tmp = Tmp::new("check");
    let inp = release_out(&tmp.0);
    let (key, _) = throwaway_key(&tmp.0);
    // The "release": a folder the list points to with file://, which --check fetches through curl like a device.
    let release = tmp.0.join("release");
    std::fs::create_dir_all(&release).unwrap();
    let base = format!("file://{}", release.display());
    let (out, site) = build(&tmp.0, &inp, &key, &["--base-url", &base]);
    assert!(out.status.success(), "{}", text(&out));
    for line in std::fs::read_to_string(site.join("github/assets.txt")).unwrap().lines() {
        let p = Path::new(line);
        std::fs::copy(p, release.join(p.file_name().unwrap())).unwrap();
    }
    let list = site.join("updates/stable/update.json");
    let out = run(&["--check", s(&list)]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(text(&out).matches("  ok ").count(), 3, "app, image, install package: {}", text(&out));

    std::fs::write(release.join(format!("pocket-ui-{VERSION}-rp-mini-v2.img.xz")), vec![8u8; 50_000]).unwrap();
    std::fs::remove_file(release.join(format!("pocket-ui-{VERSION}-rocknix-install.zip"))).unwrap();
    let out = run(&["--check", s(&list)]);
    assert_eq!(out.status.code(), Some(1));
    let t = text(&out);
    assert!(t.contains("CHANGED  sd_image"), "{t}");
    assert!(t.contains("MISSING  install_zip"), "{t}");
    assert!(t.contains("do not deploy"), "{t}");
}

#[test]
fn direct_app_is_copied_with_a_signed_identical_github_fallback() {
    let tmp = Tmp::new("direct-app");
    let inp = release_out(&tmp.0);
    let (key, public) = throwaway_key(&tmp.0);
    let (out, site) = build(&tmp.0, &inp, &key, &["--direct-app"]);
    assert!(out.status.success(), "{}", text(&out));
    let app = signed_list(&site, &public).app.unwrap();
    let name = format!("pocket-ui-{VERSION}-aarch64.tar.gz");
    assert_eq!(app.url, format!("https://pocketui.xyz/updates/stable/{name}"));
    assert_eq!(app.mirrors, [format!("https://github.com/owner/pocket-ui/releases/download/v{VERSION}/{name}")]);
    assert_eq!(app.preferred_sources, app.mirrors);
    assert_eq!(sha(&site.join("updates/stable").join(&name)), app.sha256);
    assert_eq!(sha(&site.join("github").join(&name)), app.sha256);
    let listed = Command::new(STORE_TOOL).arg("list").arg(site.join("updates/stable/update.json")).output().unwrap();
    let list = String::from_utf8_lossy(&listed.stdout);
    assert!(list.contains(&app.url) && list.contains(&app.mirrors[0]), "preflight checks every signed source: {list}");
}

#[test]
fn preflight_checks_nested_asset_packages_and_every_mirror() {
    let tmp = Tmp::new("nested-assets");
    let (key, _) = throwaway_key(&tmp.0);
    let primary = tmp.0.join("primary");
    let mirror = tmp.0.join("mirror");
    std::fs::write(&primary, b"asset").unwrap();
    let package = serde_json::json!({"version":"9", "url":format!("file://{}", primary.display()),
        "mirrors":[format!("file://{}", mirror.display())], "sha256":sha(&primary), "size":5});
    let src = tmp.0.join("app");
    std::fs::create_dir(&src).unwrap();
    std::fs::write(src.join("asset-packages.json"), serde_json::to_vec(&serde_json::json!({"format":1,
        "assets":[{"path":"cores/core.so", "size":5, "sha256":sha(&primary), "package":package}]})).unwrap()).unwrap();
    let tar = tmp.0.join("app.tar.gz");
    assert!(Command::new("tar").arg("-czf").arg(&tar).arg("-C").arg(&src).arg(".").status().unwrap().success());
    let list = tmp.0.join("update.json");
    assert!(Command::new(STORE_TOOL).args(["update", s(&key), s(&list), "app", "9", s(&tar), &format!("file://{}", tar.display())]).status().unwrap().success());
    let out = run(&["--check", s(&list)]);
    assert!(!out.status.success() && text(&out).contains("MISSING  asset"), "{}", text(&out));
    std::fs::copy(&primary, &mirror).unwrap();
    let out = run(&["--check", s(&list)]);
    assert!(out.status.success(), "{}", text(&out));
    std::fs::write(&mirror, b"wrong").unwrap();
    let out = run(&["--check", s(&list)]);
    assert!(!out.status.success() && text(&out).contains("CHANGED  asset"), "{}", text(&out));
}

/// A file that is not on the server is missing, also when a copy lies beside the list: a player's device has no such copy.
/// Only an emergency list, whose archives are deployed with it, may be checked against that folder (`--site-copy`), and a
/// file GitHub should serve never is.
#[test]
fn check_takes_a_copy_beside_the_list_only_for_the_website_and_only_when_asked() {
    let tmp = Tmp::new("check-site-assets");
    let (key, _) = throwaway_key(&tmp.0);
    let site_url = format!("file://{}", tmp.0.join("live-site").display());
    let github = tmp.0.join("github");
    let channel = tmp.0.join("out/updates/brick");
    std::fs::create_dir_all(channel.join("assets")).unwrap();
    std::fs::create_dir_all(&github).unwrap();
    let asset = channel.join("assets/brick-asset-1.tar.gz");
    std::fs::write(&asset, b"asset").unwrap();
    std::fs::copy(&asset, channel.join("brick-asset-1.tar.gz")).unwrap();
    let on_github = github.join("brick-asset-1.tar.gz");
    std::fs::copy(&asset, &on_github).unwrap();
    let package = serde_json::json!({"version":"9", "url":format!("file://{}", on_github.display()),
        "mirrors":[format!("{site_url}/updates/brick/assets/brick-asset-1.tar.gz")], "sha256":sha(&asset), "size":5});
    let src = tmp.0.join("app");
    std::fs::create_dir(&src).unwrap();
    std::fs::write(src.join("asset-packages.json"), serde_json::to_vec(&serde_json::json!({"format":1,
        "assets":[{"path":"cores/core.so", "size":5, "sha256":sha(&asset), "package":package}]})).unwrap()).unwrap();
    let tar = channel.join("app.tar.gz");
    assert!(Command::new("tar").arg("-czf").arg(&tar).arg("-C").arg(&src).arg(".").status().unwrap().success());
    let list = channel.join("update.json");
    store_tool(&["update", s(&key), s(&list), "app", "9", s(&tar), &format!("{site_url}/updates/brick/app.tar.gz")]);
    let check = |extra: &[&str]| run_env(&[&["--check", s(&list)], extra].concat(), &[("POCKETUI_SITE_URL", &site_url)]);

    let out = check(&[]);
    assert!(!out.status.success() && text(&out).contains("MISSING  app") && !text(&out).contains("not live yet"), "{}", text(&out));
    let out = check(&["--site-copy"]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(text(&out).matches("not live yet").count(), 2, "the app and one mirror: {}", text(&out));
    // The app is live, one package is not: still only with the switch.
    std::fs::create_dir_all(tmp.0.join("live-site/updates/brick")).unwrap();
    std::fs::copy(&tar, tmp.0.join("live-site/updates/brick/app.tar.gz")).unwrap();
    let out = check(&[]);
    assert!(!out.status.success() && text(&out).contains("MISSING  asset"), "{}", text(&out));
    assert!(check(&["--site-copy"]).status.success());
    // Gone from GitHub: the same bytes beside the list are no excuse, with or without the switch.
    std::fs::remove_file(&on_github).unwrap();
    for extra in [&[][..], &["--site-copy"]] {
        let out = check(extra);
        assert!(!out.status.success() && text(&out).contains(&format!("MISSING  asset 9  file://{}", on_github.display())), "{extra:?}: {}", text(&out));
    }
    // A package missing beside the list is still missing.
    std::fs::copy(&asset, &on_github).unwrap();
    std::fs::remove_file(&asset).unwrap();
    let out = check(&["--site-copy"]);
    assert!(!out.status.success() && text(&out).contains("MISSING  asset"), "{}", text(&out));
    let out = run(&["--site-copy", "--repo", "owner/pocket-ui"]);
    assert!(!out.status.success() && text(&out).contains("only goes with --check"), "{}", text(&out));
}

#[test]
fn the_old_github_only_switch_is_the_default() {
    let tmp = Tmp::new("github-primary");
    let inp = release_out(&tmp.0);
    let (key, public) = throwaway_key(&tmp.0);
    let (out, site) = build(&tmp.0, &inp, &key, &["--github-primary"]);
    assert!(out.status.success(), "{}", text(&out));
    let app = signed_list(&site, &public).app.unwrap();
    assert_eq!(app.url, format!("https://github.com/owner/pocket-ui/releases/download/v{VERSION}/pocket-ui-{VERSION}-aarch64.tar.gz"));
    assert!(app.mirrors.is_empty());
    assert!(!site.join(format!("updates/stable/pocket-ui-{VERSION}-aarch64.tar.gz")).exists(), "nothing for the website but the list");
}

/// The update list exactly as every pocket-ui from 0.1.0 to 0.2.5 reads it (their src/update.rs, unchanged in between):
/// `format`, and in every entry that is there `version`, `url`, `sha256` and `size` with these types; a field they
/// don't know is skipped. Those versions stay in players' hands and leave only through an update they can read: a
/// list they can't parse, or an app they can only get from a host their network blocks, strands every one of them.
mod oldest_client {
    #[allow(dead_code)]
    #[derive(serde::Deserialize)]
    pub struct Release {
        pub version: String,
        pub url: String,
        pub sha256: String,
        pub size: u64,
        #[serde(default)]
        pub notes: String,
    }

    /// Public 0.3.0/0.3.1 clients also know mirrors, but not preferences.
    #[allow(dead_code)]
    #[derive(serde::Deserialize)]
    pub struct MirroredRelease {
        pub version: String,
        pub url: String,
        #[serde(default)]
        pub mirrors: Vec<String>,
        pub sha256: String,
        pub size: u64,
        #[serde(default)]
        pub notes: String,
    }

    #[allow(dead_code)]
    #[derive(serde::Deserialize)]
    pub struct Manifest {
        pub format: u32,
        #[serde(default)]
        pub app: Option<Release>,
        #[serde(default)]
        pub os: Option<Release>,
        #[serde(default)]
        pub sd_image: Option<Release>,
        #[serde(default)]
        pub install_zip: Option<Release>,
    }
}

#[test]
fn every_list_we_write_is_read_by_the_oldest_pocket_ui_in_players_hands() {
    let tmp = Tmp::new("oldest-client");
    let inp = release_out(&tmp.0);
    let (key, _) = throwaway_key(&tmp.0);
    let live = tmp.0.join("live/update.json");
    std::fs::create_dir_all(live.parent().unwrap()).unwrap();
    std::fs::write(tmp.0.join("live/SYSTEM-20261101.tar"), b"a system update").unwrap();
    let made = Command::new(STORE_TOOL).args(["update", s(&key), s(&live), "os", "20261101", s(&tmp.0.join("live/SYSTEM-20261101.tar")), "https://pocketui.xyz/s.tar"]).output().unwrap();
    assert!(made.status.success());
    let release = |extra: &[&str]| {
        let (out, site) = build(&tmp.0, &inp, &key, extra);
        assert!(out.status.success(), "{extra:?}: {}", text(&out));
        std::fs::read(site.join("updates/stable/update.json")).unwrap()
    };
    let lists = [
        ("a release", release(&[])),
        ("a release over the live list", release(&["--previous", s(&live)])),
        ("an emergency release", release(&["--direct-app"])),
        // What players' 0.2.x read today (pocketui.xyz, 06.11.2026).
        ("the live 0.2.2 list", std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/update-channel/stable-0.2.2.json")).unwrap()),
    ];
    for (what, json) in lists {
        let old: oldest_client::Manifest = serde_json::from_slice(&json).unwrap_or_else(|e| panic!("{what}: 0.1.0–0.2.5 can't read it: {e}"));
        let now: Manifest = serde_json::from_slice(&json).unwrap();
        let object: serde_json::Value = serde_json::from_slice(&json).unwrap();
        let old_mirrored: oldest_client::MirroredRelease = serde_json::from_value(object["app"].clone()).unwrap();
        let (app, new) = (old.app.expect(what), now.app.expect(what));
        assert_eq!(old_mirrored.url, new.url, "0.3.0/0.3.1 keep the legacy primary");
        assert_eq!(old_mirrored.mirrors, new.mirrors, "0.3.0/0.3.1 retain their existing fallback");
        assert_eq!((&app.version, &app.sha256, app.size), (&new.version, &new.sha256, new.size), "{what}: both read the same app");
        // These clients know no other source: whatever `url` says must be a host that serves the archive.
        match what {
            "a release" | "a release over the live list" => {
                let github = format!("https://github.com/owner/pocket-ui/releases/download/v{VERSION}/pocket-ui-{VERSION}-aarch64.tar.gz");
                assert_eq!(app.url, github, "{what}: the only source an old pocket-ui tries");
                assert_eq!(new.download_urls("https://pocketui.xyz/updates/stable/update.json"), [github], "{what}: and the only one of a new one");
            }
            _ => assert!(app.url.starts_with("https://pocketui.xyz/updates/"), "{what}: {}", app.url),
        }
    }
    // The archive as 0.1.0 to 0.2.5 install it (their untar.rs): only plain files and folders (a link, device or anything else
    // refuses the whole update), pocket-ui and pocket-core at the top, both printing `<name> <version>` (checked on the device).
    let (_, site) = build(&tmp.0, &inp, &key, &[]);
    let listing = Command::new("tar").arg("-tvzf").arg(site.join(format!("github/pocket-ui-{VERSION}-aarch64.tar.gz"))).output().unwrap();
    let listing = String::from_utf8_lossy(&listing.stdout);
    assert!(listing.lines().all(|l| l.starts_with('-') || l.starts_with('d')), "{listing}");
    for program in ["pocket-ui", "pocket-core"] {
        assert!(listing.lines().any(|l| l.split_whitespace().last() == Some(program)), "{program} at the top: {listing}");
    }
}

#[test]
fn a_version_other_than_plain_numbers_is_refused() {
    let tmp = Tmp::new("versions");
    let inp = release_out(&tmp.0);
    let (key, _) = throwaway_key(&tmp.0);
    // 0.3.0-rc1 would count as newer than 0.3.0 on every pocket-ui (update::newer), 0.3 as older than 0.3.0.
    for bad in ["9.9.9-rc1", "9.9.9-beta.1", "9.9.9-rc.1", "9.9", "9.9.9.1", "v9.9.9", "9.9.9+dev"] {
        let (out, _) = build(&tmp.0, &inp, &key, &["--version", bad]);
        assert_eq!(out.status.code(), Some(2), "{bad}: {}", text(&out));
        assert!(text(&out).contains("plain X.Y.Z"), "{bad}: {}", text(&out));
    }
    let (out, _) = build(&tmp.0, &inp, &key, &["--version", VERSION]);
    assert!(out.status.success(), "{}", text(&out));
}

#[test]
fn beta_channels_accept_semver_prereleases_and_four_part_versions_while_refusing_malformed() {
    let tmp = Tmp::new("beta-versions");
    let (key, public) = throwaway_key(&tmp.0);
    let make_inp = |ver: &str| {
        let out = tmp.0.join(format!("in-{ver}"));
        std::fs::create_dir_all(out.join("bin")).unwrap();
        std::fs::write(out.join("bin/pocket-ui"), fake_program(183, &format!("pocket-ui {ver}"))).unwrap();
        std::fs::write(out.join("bin/pocket-core"), fake_program(183, &format!("pocket-core {ver}"))).unwrap();
        std::fs::write(out.join("NOTES.txt"), b"Beta notes.").unwrap();
        out
    };
    for (channel, ver) in [
        ("beta", "0.11.1-beta.1"),
        ("stable-beta", "0.11.1-rc.2"),
        ("darkos-beta", "0.11.0.1"),
    ] {
        let inp = make_inp(ver);
        let (out, site) = build(&tmp.0, &inp, &key, &["--channel", channel, "--version", ver, "--github-primary"]);
        assert!(out.status.success(), "{channel}/{ver}: {}", text(&out));
        let path = site.join(format!("updates/{channel}/update.json"));
        let manifest = parse_manifest(
            &std::fs::read(&path).unwrap(),
            &std::fs::read_to_string(path.with_extension("json.sig")).unwrap(),
            &public,
        )
        .unwrap();
        assert_eq!(manifest.app.unwrap().version, ver);
    }
    let inp = release_out(&tmp.0);
    for bad in ["0.11.1-beta.0", "0.11.1-rc1", "0.11.1-alpha.1", "0.11.1+dev", "0.11.a.1", "0.11.0.1-beta.1", "v0.11.1-beta.1"] {
        let (out, _) = build(&tmp.0, &inp, &key, &["--channel", "beta", "--version", bad, "--github-primary"]);
        assert_eq!(out.status.code(), Some(2), "{bad}: {}", text(&out));
    }
}

#[test]
fn check_takes_the_website_copy_next_to_the_list_before_it_is_live() {
    let tmp = Tmp::new("check-site");
    let inp = release_out(&tmp.0);
    let (key, _) = throwaway_key(&tmp.0);
    let (release, live_site) = (tmp.0.join("release"), tmp.0.join("live-site"));
    std::fs::create_dir_all(&release).unwrap();
    let site_url = format!("file://{}", live_site.display());
    let site = tmp.0.join("site");
    let args = ["--repo", "owner/pocket-ui", "--in", s(&inp), "--out", s(&site), "--key", s(&key), "--allow-foreign-key", "--direct-app", "--base-url", &format!("file://{}", release.display())];
    let out = Command::new("sh").arg(script("scripts/release-channel.sh")).args(args).env("STORE_TOOL", STORE_TOOL).env("POCKETUI_SITE_URL", &site_url).env_remove("POCKETUI_SIGNING_KEY").output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    for line in std::fs::read_to_string(site.join("github/assets.txt")).unwrap().lines() {
        std::fs::copy(line, release.join(Path::new(line).file_name().unwrap())).unwrap();
    }
    let list = site.join("updates/stable/update.json");
    let next = std::fs::read_to_string(site.join("NEXT-STEPS.txt")).unwrap();
    assert!(next.contains("update.json --site-copy"), "{next}");
    let check = || run_env(&["--check", s(&list), "--site-copy"], &[("POCKETUI_SITE_URL", &site_url)]);
    // The website is not deployed yet: its app is the copy next to the list; the GitHub mirror is checked for real.
    let out = run_env(&["--check", s(&list)], &[("POCKETUI_SITE_URL", &site_url)]);
    assert!(!out.status.success() && text(&out).contains("MISSING  app"), "{}", text(&out));
    let out = check();
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("not live yet"), "{}", text(&out));
    // A changed copy next to the list is no excuse.
    let name = format!("pocket-ui-{VERSION}-aarch64.tar.gz");
    std::fs::write(site.join("updates/stable").join(&name), b"other bytes").unwrap();
    let out = check();
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(text(&out).contains("CHANGED  app"), "{}", text(&out));
}

#[test]
fn brick_channel_uses_github_alone_and_the_website_copy_only_in_an_emergency() {
    let tmp = Tmp::new("brick-source-order");
    let inp = release_out(&tmp.0);
    let (key, public) = throwaway_key(&tmp.0);
    let name = format!("pocket-ui-{VERSION}-aarch64.tar.gz");
    for (extra, mirrors) in [(&[][..], vec![]), (&["--direct-app"], vec![format!("https://pocketui.xyz/updates/brick/{name}")])] {
        let (out, site) = build(&tmp.0, &inp, &key, &[&["--channel", "brick"], extra].concat());
        assert!(out.status.success(), "{}", text(&out));
        let path = site.join("updates/brick/update.json");
        let app = parse_manifest(&std::fs::read(&path).unwrap(), &std::fs::read_to_string(path.with_extension("json.sig")).unwrap(), &public).unwrap().app.unwrap();
        assert_eq!(app.url, format!("https://github.com/owner/pocket-ui/releases/download/v{VERSION}/{name}"));
        assert_eq!(app.mirrors, mirrors, "{extra:?}");
        let copy = site.join("updates/brick").join(&name);
        assert_eq!(copy.is_file(), !mirrors.is_empty(), "{extra:?}");
        if copy.is_file() {
            assert_eq!(sha(&copy), app.sha256);
        }
    }
}

/// Every reader in players' hands, with three different addresses: which ones it tries, in which order.
#[test]
fn every_reader_tries_the_signed_sources_in_its_own_order() {
    let (preferred, url, mirror) = ("https://preferred.example/a", "https://url.example/a", "https://mirror.example/a");
    let list = "https://pocketui.xyz/updates/stable/update.json";
    let entry = |url: &str, preferred: &[&str], mirrors: &[&str]| serde_json::json!({"version":"9", "url":url, "mirrors":mirrors,
        "preferred_sources":preferred, "sha256":"0".repeat(64), "size":1});
    let readers = |entry: &serde_json::Value| {
        let first: oldest_client::Release = serde_json::from_value(entry.clone()).unwrap(); // 0.1.0 to 0.2.5
        let mirrored: oldest_client::MirroredRelease = serde_json::from_value(entry.clone()).unwrap(); // 0.3.0, 0.3.1
        let now: pocket_ui::update::Release = serde_json::from_value(entry.clone()).unwrap(); // from 0.3.2 on
        (vec![first.url], [vec![mirrored.url], mirrored.mirrors].concat(), now.download_urls(list))
    };
    let owned = |urls: &[&str]| urls.iter().map(|u| u.to_string()).collect::<Vec<_>>();
    assert_eq!(readers(&entry(url, &[preferred], &[mirror])), (owned(&[url]), owned(&[url, mirror]), owned(&[preferred, url, mirror])));
    let github = "https://github.com/robbyczgw-cla/pocket-ui/releases/download/v9/a";
    assert_eq!(readers(&entry(github, &[], &[])), (owned(&[github]), owned(&[github]), owned(&[github])));

    // An empty `url` can be read, and leaves the oldest pocket-ui without any source: such a list is refused before it is live.
    let tmp = Tmp::new("empty-url");
    let path = tmp.0.join("update.json");
    std::fs::write(&path, serde_json::json!({"format":1, "app":entry("", &[github], &[github])}).to_string()).unwrap();
    let out = source_policy(&["stable", s(&path)]);
    assert!(!out.status.success() && text(&out).contains("stable app: url names a source"), "{}", text(&out));
}

/// The three places an address can stand in, each wrong on its own in an otherwise good signed list.
const FIELDS: [&str; 3] = ["url", "preferred_sources", "mirrors"];

#[test]
fn a_list_that_names_the_website_in_any_field_is_refused() {
    let tmp = Tmp::new("source-policy");
    let (key, _) = throwaway_key(&tmp.0);
    let file = tmp.0.join("archive");
    std::fs::write(&file, b"archive").unwrap();
    let github = |name: &str| format!("https://github.com/owner/pocket-ui/releases/download/v9/{name}");
    for (channel, kind) in [("stable", "app"), ("stable", "hakux"), ("stable", "install_zip"), ("brick", "app"), ("darkos", "app")] {
        let website = format!("https://pocketui.xyz/updates/{channel}/a.tar.gz");
        for wrong in [None, Some("url"), Some("preferred_sources"), Some("mirrors")] {
            let list = tmp.0.join(format!("{channel}-{kind}-{}.json", wrong.unwrap_or("good")));
            let at = |field: &str| if wrong == Some(field) { website.clone() } else { github("a.tar.gz") };
            store_tool(&["update", s(&key), s(&list), "app", "9", s(&file), &github("a.tar.gz")]);
            store_tool(&["update", s(&key), s(&list), kind, "9", s(&file), &at("url")]);
            store_tool(&["prefer", s(&key), s(&list), kind, &at("preferred_sources")]);
            store_tool(&["mirror", s(&key), s(&list), kind, &at("mirrors")]);
            let out = source_policy(&[channel, s(&list), "owner/pocket-ui"]);
            match wrong {
                None => assert!(out.status.success(), "{channel} {kind}: {}", text(&out)),
                Some(field) => {
                    assert!(!out.status.success(), "{channel} {kind}: {field} on the website passed");
                    assert!(text(&out).contains(&format!("{channel} {kind}: {field} names a source")), "{}", text(&out));
                    let out = source_policy(&[channel, s(&list), "owner/pocket-ui", "--site-mirror"]);
                    assert!(out.status.success(), "{channel} {kind} {field}: {}", text(&out));
                }
            }
        }
    }
    // The emergency switch opens the channel's own folder and nothing else; GitHub means this repository's release files.
    let list = tmp.0.join("elsewhere.json");
    for url in [
        "https://pocketui.xyz/updates/stable/a.tar.gz",
        "https://pocketui.xyz/updates/brick/../stable/a.tar.gz",
        "https://pocketui.xyz.example/updates/brick/a.tar.gz",
        "http://pocketui.xyz/updates/brick/a.tar.gz",
        "https://github.com/other/pocket-ui/releases/download/v9/a.tar.gz",
        "https://github.com/owner/pocket-ui/releases/download/../../../../other/a.tar.gz",
        "https://github.com/owner/pocket-ui/releases/download/%2e%2e/a.tar.gz",
        "a.tar.gz",
    ] {
        store_tool(&["update", s(&key), s(&list), "app", "9", s(&file), url]);
        let out = source_policy(&["brick", s(&list), "owner/pocket-ui", "--site-mirror"]);
        assert!(!out.status.success() && text(&out).contains("brick app: url names a source"), "{url}: {}", text(&out));
    }
}

#[test]
fn an_app_archive_whose_parts_name_the_website_is_refused() {
    let tmp = Tmp::new("part-policy");
    let (key, _) = throwaway_key(&tmp.0);
    let github = "https://github.com/owner/pocket-ui/releases/download/v9";
    let src = tmp.0.join("src");
    std::fs::create_dir(&src).unwrap();
    // One good part and one that is wrong in a single field; the archive is packed, hashed and signed anew each time.
    let make = |channel: &str, wrong: Option<&str>| {
        let at = |field: &str| if wrong == Some(field) { format!("https://pocketui.xyz/updates/{channel}/assets/b.tar.gz") } else { format!("{github}/b.tar.gz") };
        let part = |path: &str, package: serde_json::Value| serde_json::json!({"path":path, "size":1, "sha256":"0".repeat(64), "package":package});
        let assets = [
            part("cores/a.so", serde_json::json!({"version":"9", "url":format!("{github}/a.tar.gz"), "mirrors":[], "size":1, "sha256":"0".repeat(64)})),
            part("cores/b.so", serde_json::json!({"version":"9", "url":at("url"), "preferred_sources":[at("preferred_sources")], "mirrors":[at("mirrors")],
                "size":1, "sha256":"0".repeat(64)})),
        ];
        std::fs::write(src.join("asset-packages.json"), serde_json::json!({"format":1, "assets":assets}).to_string()).unwrap();
        let tar = tmp.0.join(format!("{channel}-{}.tar.gz", wrong.unwrap_or("good")));
        assert!(Command::new("tar").arg("-czf").arg(&tar).arg("-C").arg(&src).arg(".").status().unwrap().success());
        let list = tar.with_extension("json");
        store_tool(&["update", s(&key), s(&list), "app", "9", s(&tar), &format!("{github}/app.tar.gz")]);
        (list, tar)
    };
    for channel in ["brick", "darkos"] {
        let (list, good) = make(channel, None);
        let out = source_policy(&[channel, s(&list), "owner/pocket-ui", "--app", s(&good)]);
        assert!(out.status.success() && text(&out).contains("(2 parts)"), "{}", text(&out));
        // The same length and still a readable archive (a byte of gzip's time stamp): only the hash tells.
        let (altered, mut bytes) = (tmp.0.join("altered.tar.gz"), std::fs::read(&good).unwrap());
        bytes[4] ^= 1;
        std::fs::write(&altered, bytes).unwrap();
        let out = source_policy(&[channel, s(&list), "owner/pocket-ui", "--app", s(&altered)]);
        assert!(!out.status.success() && text(&out).contains("is not the archive the list names"), "{}", text(&out));
        for field in FIELDS {
            let (list, tar) = make(channel, Some(field));
            let args = [channel, s(&list), "owner/pocket-ui", "--app", s(&tar)];
            let out = source_policy(&args);
            assert!(!out.status.success() && text(&out).contains(&format!("{channel} part cores/b.so: {field} names a source")), "{field}: {}", text(&out));
            assert!(source_policy(&[&args[..], &["--site-mirror"]].concat()).status.success(), "{channel} {field}");
            // Another archive than the one the list names proves nothing.
            let out = source_policy(&[channel, s(&list), "owner/pocket-ui", "--app", s(&good)]);
            assert!(!out.status.success() && text(&out).contains("is not the archive the list names"), "{}", text(&out));
        }
    }
}

/// deploy/darkos/prepare-update.sh with the real store-tool: it verifies with the key built into pocket-ui, so a small
/// wrapper names the throwaway key there.
#[test]
fn a_darkos_update_names_github_alone_and_the_website_only_in_an_emergency() {
    let tmp = Tmp::new("darkos-sources");
    let (key, public) = throwaway_key(&tmp.0);
    let app = tmp.0.join("app");
    std::fs::create_dir_all(app.join("port-data")).unwrap();
    for (name, data) in [("DARKOS-PORT", "1\n"), ("RELEASE", "9.9.9\n"), ("start.sh", "#!/bin/sh\n"), ("port-data/systems.py", "x")] {
        std::fs::write(app.join(name), data).unwrap();
    }
    let tool = tmp.0.join("tool.sh");
    executable::publish(&tool, format!("#!/bin/sh\n[ \"$1\" != verify ] || set -- \"$@\" '{}'\nexec '{STORE_TOOL}' \"$@\"\n", key.display())).unwrap();
    let parts = "https://github.com/owner/pocket-ui/releases/download/parts-1";
    let release = "https://github.com/owner/pocket-ui/releases/download/v9.9.9";
    let prepare = |channel: &str, mirror: Option<&str>| {
        let out = tmp.0.join(format!("out-{channel}-{}", mirror.unwrap_or("none")));
        let mut cmd = Command::new("sh");
        cmd.arg(script("deploy/darkos/prepare-update.sh")).args([s(&app), s(&out), parts])
            .env("STORE_TOOL", &tool).env("POCKETUI_SIGNING_KEY", &key).env("CHANNEL", channel).env("APP_BASE_URL", release).env_remove("SITE_MIRROR");
        if let Some(value) = mirror {
            cmd.env("SITE_MIRROR", value);
        }
        (cmd.output().unwrap(), out)
    };
    let name = "pocket-ui-darkos-9.9.9.tar.gz";
    for channel in ["darkos", "darkos-test"] {
        for mirror in [None, Some("0"), Some("1")] {
            let (out, dir) = prepare(channel, mirror);
            assert!(out.status.success(), "{channel} {mirror:?}: {}", text(&out));
            let list = dir.join("updates").join(channel).join("update.json");
            let entry = parse_manifest(&std::fs::read(&list).unwrap(), &std::fs::read_to_string(list.with_extension("json.sig")).unwrap(), &public).unwrap().app.unwrap();
            let tar = dir.join("release").join(name);
            let unpacked = dir.join("unpacked");
            pocket_ui::untar::unpack(&std::fs::read(&tar).unwrap(), &unpacked).unwrap();
            let json: serde_json::Value = serde_json::from_slice(&std::fs::read(unpacked.join("asset-packages.json")).unwrap()).unwrap();
            let package = &json["assets"][0]["package"];
            let part = package["url"].as_str().unwrap().strip_prefix(&format!("{parts}/")).expect("GitHub is the first source of a part");
            assert!(entry.mirrors.is_empty() && entry.preferred_sources.is_empty());
            let policy = |extra: &[&str]| source_policy(&[&["darkos", s(&list), "owner/pocket-ui", "--app", s(&tar)], extra].concat()).status.success();
            if mirror == Some("1") {
                // GitHub has other bytes under this name, so the website is the only source of this archive.
                assert_eq!(entry.url, format!("https://pocketui.xyz/updates/{channel}/{name}"));
                assert_eq!(package["mirrors"], serde_json::json!([format!("https://pocketui.xyz/updates/{channel}/assets/{part}")]));
                assert!(!policy(&[]), "such a list is no normal release");
                assert_eq!(policy(&["--site-mirror"]), channel == "darkos", "each channel only its own folder");
            } else {
                assert_eq!(entry.url, format!("{release}/{name}"));
                assert_eq!(package["mirrors"], serde_json::json!([]));
                assert!(policy(&[]));
            }
        }
    }
    let (out, dir) = prepare("darkos", Some("yes"));
    assert!(!out.status.success() && !dir.exists(), "{}", text(&out));
}

#[test]
fn brick_parts_keep_unchanged_bytes_on_their_existing_github_release() {
    python_suite("scripts/test-brick-repoint-parts.py", 3);
}

#[test]
fn small_update_packages_name_github_alone() {
    python_suite("scripts/test-brick-update-pack.py", 6);
}

#[test]
fn a_published_brick_update_names_github_alone_and_carries_its_sources() {
    // The publisher is maintainer tooling: a tree without it has nothing to test, one with it must have the suite.
    if script("scripts/brick-publish.sh").is_file() {
        python_suite("scripts/test-brick-publish-sources.py", 7);
    }
}
