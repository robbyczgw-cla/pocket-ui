//! The Cabinet's own frames with helper threads (`shelf_bake`), painted by the real program: the same picture with none
//! and with three, the first one shared among threads, and a step along the shelf made by the UI thread alone.
//!
//! Needs python3 on Linux without a compositor (scripts/wayland-stub.py), as tests/shelf_moves.rs.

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
    let child = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), path.to_str().unwrap()]).spawn().expect("python3 for scripts/wayland-stub.py");
    let stub = Stub { path, child };
    test_clock::wait_for(|| stub.path.exists(), std::time::Duration::from_secs(2), "Wayland stub listening");
    Some(stub)
}

/// One line `cabinet: N pictures made at once, B of them by H helpers`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Made {
    pictures: usize,
    by_helpers: usize,
    helpers: usize,
}

struct Card {
    tmp: tempfile::TempDir,
    stub: Option<Stub>,
}

impl Card {
    /// The made-up library, its games worn, with stickers and some of them in the recent games.
    fn new() -> Card {
        let tmp = tempfile::tempdir().unwrap();
        let made = Command::new("python3")
            .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), tmp.path().to_str().unwrap(), "dark"])
            .stdout(std::process::Stdio::null())
            .status()
            .expect("python3 for scripts/curator-fake-library.py");
        assert!(made.success());
        let stub = wayland(tmp.path());
        Card { tmp, stub }
    }

    /// The Cabinet after `keys`, and what its frames made.
    fn shot(&self, keys: &str, helpers: usize) -> (Vec<u8>, Vec<Made>) {
        let name = format!("{keys}-{helpers}");
        let data = self.tmp.path().join(format!("data-{name}"));
        copy_dir(&self.tmp.path().join("data"), &data);
        let file = self.tmp.path().join(format!("{name}.png"));
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
        cmd.args(["--snapshot", &format!("cabinet:{keys}"), file.to_str().unwrap()])
            .env("POCKETUI_MOCK", "1")
            .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .env("POCKETUI_LANG", "en")
            .env("POCKETUI_SEALED", "1")
            .env("POCKETUI_SNAPSHOT_FROZEN", "all")
            .env("POCKETUI_SNAPSHOT_SIZE", "1280x720")
            .env("POCKETUI_ES_SYSTEMS", self.tmp.path().join("es_systems.cfg"))
            .env("POCKETUI_DATA", &data)
            .env("POCKETUI_FRAME_LOG", "1")
            .env("POCKETUI_SHELF_HELPERS", helpers.to_string());
        if let Some(stub) = &self.stub {
            cmd.env("WAYLAND_DISPLAY", &stub.path);
        }
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
        let said = String::from_utf8_lossy(&out.stdout);
        let made = said
            .lines()
            .filter(|l| l.contains(" pictures made at once, "))
            .map(|l| {
                let n: Vec<usize> = l.split_whitespace().filter_map(|w| w.parse().ok()).collect();
                Made { pictures: n[0], by_helpers: n[1], helpers: n[2] }
            })
            .collect();
        (std::fs::read(file).unwrap(), made)
    }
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

#[test]
fn the_first_shelf_is_shared_and_the_same_whoever_paints_it() {
    let card = Card::new();
    let mut most = 0;
    for keys in ["", "ddd", "drr"] {
        let (alone, one) = card.shot(keys, 0);
        let (shared, three) = card.shot(keys, 3);
        assert!(alone == shared, "cabinet:{keys}: another picture with helpers");
        assert!(one[0].pictures >= 6 && one.iter().all(|m| m.helpers == 0), "{one:?}");
        assert_eq!(three[0].helpers, 3, "{three:?}");
        assert!(three[0].by_helpers > 0, "the helpers made none of {three:?}");
        // The same work either way: nothing left out for the loop that paints, nothing made for nobody.
        let pictures = |m: &[Made]| m.iter().map(|m| m.pictures).collect::<Vec<_>>();
        assert_eq!(pictures(&one), pictures(&three), "cabinet:{keys}");
        most = most.max(pictures(&three).into_iter().max().unwrap());
    }
    assert!(most >= 15, "no whole shelf of new cases among them ({most})");
}

#[test]
fn a_step_along_the_shelf_starts_no_thread() {
    let card = Card::new();
    let (_, made) = card.shot("rrrrrrrrrrrr", 3);
    assert_eq!(made[0].helpers, 3, "{made:?}");
    let steps = &made[1..];
    assert!(!steps.is_empty(), "no step brought a new case into view: this test proves nothing ({made:?})");
    assert!(steps.iter().all(|m| m.pictures <= 4 && m.helpers == 0), "{made:?}");
}
