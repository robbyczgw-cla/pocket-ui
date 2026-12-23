//! Only a screenshot attached to the game or its active automatic state
//! can stand for a system launch. Manual slots do not describe Continue.
use std::path::{Path, PathBuf};

pub fn system_shot(sd: &Path, data: &Path, rom: &Path) -> Option<PathBuf> {
    let folder = rom.strip_prefix(sd.join("Roms")).ok()?.iter().next()?.to_str()?;
    let system = crate::library::system_of_folder(folder)?.0;
    let r = crate::core::resolver::Resolver::focused(sd, data, false, &[rom]).ok()?;
    let paths = r.selected(system, rom).ok()?;
    let auto = paths.auto();
    let picture = crate::core::saves::with_suffix(&auto, ".png");
    (auto.is_file() && picture.is_file()).then_some(picture)
}

#[test]
fn only_the_selected_cores_automatic_picture_is_shown() {
    let sd = std::env::temp_dir().join(format!("mini-shots-{}", std::process::id()));
    let data = sd.join("data");
    let rom = sd.join("Roms/GBA/Golden Sun.gba");
    let root = sd.join("Saves/CurrentProfile/states");
    for path in [
        &rom,
        &sd.join("RetroArch/.retroarch/cores/gpsp_libretro.so"),
        &root.join("gpSP/Golden Sun.state3.png"),
        &root.join("mGBA/Golden Sun.state.auto.png"),
        &root.join("gpSP/Golden Sun.state.auto"),
    ] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"x").unwrap();
    }
    assert!(system_shot(&sd, &data, &rom).is_none());
    let pic = root.join("gpSP/Golden Sun.state.auto.png");
    std::fs::write(&pic, b"png").unwrap();
    assert_eq!(system_shot(&sd, &data, &rom), Some(pic));
    std::fs::remove_dir_all(sd).unwrap();
}
