//! Visual & layout regression test for automatic battery-save history (`app_save_history`,
//! `save_history_page`): renders `save-history:empty`, `save-history:list`, `save-history:confirm`,
//! and `save-history:more` across English & German, Normal & Large text, Dark & Light appearance,
//! and standard (1280×720) & TrimUI Brick (1024×768) resolutions.
//!
//! Asserts:
//! - Zero untranslated strings in German (`POCKETUI_I18N_MISSES`)
//! - Zero text overlaps or edge clips (`POCKETUI_TEXT_BOXES`: O/V/E/X)
//! - Empty state renders visible text (never blank)
//! - Empty, list, and armed confirmation produce distinct frames

use std::path::{Path, PathBuf};
use std::process::Command;

include!("common/root.rs");

struct Stub {
    path: PathBuf,
    child: std::process::Child,
}

impl Drop for Stub {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wayland(tmp: &Path) -> Option<Stub> {
    if !cfg!(target_os = "linux") || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|w| !w.is_empty()) {
        return None;
    }
    let path = tmp.join("wayland-stub");
    let child = Command::new("python3")
        .args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), path.to_str().unwrap()])
        .spawn()
        .expect("python3 for scripts/wayland-stub.py");
    let stub = Stub { path, child };
    test_clock::wait_for(|| stub.path.exists(), std::time::Duration::from_secs(2), "Wayland stub listening");
    Some(stub)
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(e.file_name());
        if e.path().is_dir() {
            copy_dir(&e.path(), &target);
        } else {
            std::fs::copy(e.path(), target).unwrap();
        }
    }
}

fn read_png(path: &Path) -> (usize, usize, Vec<u32>) {
    let mut reader = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).expect("snapshot written")))
        .read_info()
        .unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    let ch = info.color_type.samples();
    let px = buf[..info.buffer_size()]
        .chunks_exact(ch)
        .map(|p| (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32)
        .collect();
    (info.width as usize, info.height as usize, px)
}

fn ink(shot: &(usize, usize, Vec<u32>), (x, y, w, h): (usize, usize, usize, usize)) -> usize {
    let bg = shot.2[0];
    (y..(y + h).min(shot.1))
        .flat_map(|row| (x..(x + w).min(shot.0)).map(move |col| (row, col)))
        .filter(|&(row, col)| shot.2[row * shot.0 + col] != bg)
        .count()
}

fn set_light(data: &Path) {
    let path = data.join("settings.json");
    let mut v: serde_json::Value = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    v["appearance"] = serde_json::json!("light");
    std::fs::write(&path, serde_json::to_vec(&v).unwrap()).unwrap();
}

#[allow(clippy::too_many_arguments)]
fn render(
    bin: &Path,
    tmp: &Path,
    stub: Option<&Stub>,
    tag: &str,
    state: &str,
    lang: &str,
    text_size: &str,
    light: bool,
    dims: Option<&str>,
) -> (usize, usize, Vec<u32>) {
    let data = tmp.join(format!("data-{tag}"));
    copy_dir(&tmp.join("lib").join("data"), &data);
    if light {
        set_light(&data);
    }
    let png = tmp.join(format!("{tag}.png"));
    let misses = tmp.join(format!("{tag}.misses.tsv"));
    let boxes = tmp.join(format!("{tag}.boxes.tsv"));
    let mut cmd = Command::new(bin);
    if let Some(s) = stub {
        cmd.env("WAYLAND_DISPLAY", &s.path);
    }
    if let Some(d) = dims {
        cmd.env("POCKETUI_SNAPSHOT_SIZE", d);
    }
    let out = cmd
        .args(["--snapshot", state, png.to_str().unwrap()])
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .env("POCKETUI_ES_SYSTEMS", tmp.join("lib").join("es_systems.cfg"))
        .env("POCKETUI_DATA", &data)
        .env("POCKETUI_LANG", lang)
        .env("POCKETUI_TEXT_SIZE", text_size)
        .env("POCKETUI_I18N_MISSES", &misses)
        .env("POCKETUI_TEXT_BOXES", &boxes)
        .env_remove("POCKETUI_SCREENSHOTS")
        .output()
        .expect("run pocket-ui");
    assert!(out.status.success(), "{tag} ({state}): {}", String::from_utf8_lossy(&out.stderr));

    // Verify German translations actually fired (at least one `O\t` line, and no untranslated English UI lines).
    if lang == "de" && misses.exists() {
        let raw = std::fs::read_to_string(&misses).unwrap_or_default();
        assert!(raw.lines().any(|l| l.starts_with("O\t")), "{tag} ({state}) had no translated DE lines:\n{raw}");
        for forbidden in ["Older saves", "No older saves yet", "In-game save", "Before restore", "Restore now", "Back"] {
            assert!(
                !raw.lines().any(|l| l == format!("M\t{forbidden}")),
                "{tag} ({state}) showed untranslated English string '{forbidden}'"
            );
        }
    }

    // Zero text overlaps / edge clips.
    if boxes.exists() {
        let raw = std::fs::read_to_string(&boxes).unwrap_or_default();
        let problems: Vec<&str> = raw
            .lines()
            .filter(|l| l.starts_with("O\t") || l.starts_with("V\t") || l.starts_with("E\t") || l.starts_with("X\t"))
            .collect();
        assert!(problems.is_empty(), "{tag} ({state}) layout problems:\n{}", problems.join("\n"));
    }

    if let Ok(export) = std::env::var("POCKETUI_SAVE_HIST_OUT") {
        let dir = PathBuf::from(export);
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::copy(&png, dir.join(format!("{tag}.png")));
    }

    read_png(&png)
}

#[test]
fn save_history_pages_fit_in_en_de_normal_large_dark_light_and_brick() {
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let tmp = tempfile::tempdir().unwrap();
    let lib = tmp.path().join("lib");
    let status = Command::new("python3")
        .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), lib.to_str().unwrap()])
        .status()
        .expect("curator-fake-library.py");
    assert!(status.success());
    let stub = wayland(tmp.path());

    // Core matrix: EN/DE × Normal/Large × Dark/Light × Standard/Brick
    let empty_en = render(&bin, tmp.path(), stub.as_ref(), "empty-en-med-dark", "save-history:empty", "en", "medium", false, None);
    let list_en = render(&bin, tmp.path(), stub.as_ref(), "list-en-med-dark", "save-history:list", "en", "medium", false, None);
    let confirm_en = render(&bin, tmp.path(), stub.as_ref(), "confirm-en-med-dark", "save-history:confirm", "en", "medium", false, None);
    let _more_en = render(&bin, tmp.path(), stub.as_ref(), "more-en-med-dark", "save-history:more", "en", "medium", false, None);

    // Empty state is visibly populated (not blank), and empty/list/confirm are distinct.
    assert!(ink(&empty_en, (40, 180, empty_en.0 - 80, 300)) > 200, "empty state body must show readable copy");
    assert_ne!(empty_en.2, list_en.2, "list view differs from empty state");
    assert_ne!(list_en.2, confirm_en.2, "armed confirmation differs from list view");

    // German + Large text + Light theme + Brick 1024x768.
    for (tag, state, lang, size, light, dims) in [
        ("empty-de-large-dark", "save-history:empty", "de", "large", false, None),
        ("list-de-large-dark", "save-history:list", "de", "large", false, None),
        ("confirm-de-large-dark", "save-history:confirm", "de", "large", false, None),
        ("more-de-large-dark", "save-history:more", "de", "large", false, None),
        ("list-en-med-light", "save-history:list", "en", "medium", true, None),
        ("confirm-de-large-light", "save-history:confirm", "de", "large", true, None),
        ("empty-de-large-brick", "save-history:empty", "de", "large", false, Some("1024x768")),
        ("list-de-large-brick", "save-history:list", "de", "large", false, Some("1024x768")),
        ("confirm-de-large-brick", "save-history:confirm", "de", "large", false, Some("1024x768")),
        ("more-de-med-brick", "save-history:more", "de", "medium", false, Some("1024x768")),
    ] {
        let shot = render(&bin, tmp.path(), stub.as_ref(), tag, state, lang, size, light, dims);
        assert!(ink(&shot, (20, 120, shot.0 - 40, shot.1 - 200)) > 200, "{tag} must have visible body content");
    }
}
