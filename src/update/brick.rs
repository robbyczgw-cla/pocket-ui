//! Atomic app-folder updates on the standalone Brick card.
use super::*;

/// What the unpacked program folder may take next to the download, for the space check before it: the folder is a little over
/// twice its .tar.gz (programs and cores), so three times leaves room. The list has no unpacked size.
const BRICK_UNPACKED_FACTOR: u64 = 3;
/// Kept free on the card besides: a full card stops saves and logs.
const BRICK_SPARE: u64 = 32 << 20;
/// No program folder is bigger than this unpacked; a tar that says otherwise is refused while it unpacks.
const BRICK_MAX_UNPACKED: u64 = 2 << 30;
/// What the program folder must hold before it may replace the one that runs (deploy/brick/boot.sh and start.sh rely on them).
const BRICK_REQUIRED: [&str; 7] = [
    "start.sh",
    "RELEASE",
    "bin/pocket-ui",
    "bin/pocket-core",
    "bin/pocket-fb",
    "bin/brick-hw",
    "msg/starting.png",
];

pub(super) fn card_full(needed: u64) -> String {
    format!(
        "The SD card is too full for this update: it needs {} MB more. Nothing was changed.",
        needed.div_ceil(1 << 20)
    )
}

/// The Brick card's update (docs/TRIMUI-BRICK-REMOTE.md): the tarball is the program folder `app/`, optionally referencing separate verified assets (the card's
/// pocket-ui folder). Download all archives into RAM (resumed within this boot), verify size and sha256 against the signed list, then unpack into
/// `app.new`, checked (the files the start scripts need, `RELEASE` = the version, `sh -n start.sh`, both programs print the version),
/// marked `.ready`; then `update-pending` and two renames: `app` becomes `app.previous` (the way back), `app.new` becomes `app`.
/// A failure before the renames leaves `app` as it was; deploy/brick/boot.sh finishes or undoes renames a power cut interrupted, and
/// puts `app.previous` back when the new version does not show its first picture. Roms, Saves, covers and `storage/` are not
/// touched. The caller restarts pocket-ui (`RESTART_CODE`).
pub fn install_brick(rel: &Release, manifest_url: &str, card: &Path, cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<(), String> {
    install_brick_with(
        &TOOLS,
        rel,
        manifest_url,
        card,
        cancel,
        progress,
        &|p| crate::starter::free_bytes(p),
        &crate::untar::unpack_file_throttled_skipping,
    )
}

/// How `install_brick` unpacks (`untar::unpack_file_skipping`: the fourth argument names what is not to be unpacked, the last one
/// hears the archive's bytes read so far); the tests put a full card in its place.
type Unpack<'a> = &'a dyn Fn(&Path, &Path, u64, &dyn Fn(&str) -> bool, &dyn Fn(u64)) -> Result<Vec<crate::untar::Entry>, crate::untar::Refused>;

pub(super) fn install_brick_with(
    tools: &Tools,
    rel: &Release,
    manifest_url: &str,
    card: &Path,
    cancel: &Cancel,
    progress: &dyn Fn(u64),
    free: &dyn Fn(&Path) -> Option<u64>,
    unpack: Unpack,
) -> Result<(), String> {
    install_folder_with(tools, rel, manifest_url, card, cancel, progress, free, unpack, Folder::Brick)
}

/// Which card's program folder an update replaces: each has its own required files and, for the ports, a marker file
/// (`DARKOS-PORT`, `BASEOS-PORT`) that must say `1`, so a tarball for another system is never put in place.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Folder {
    Brick,
    Darkos,
    Baseos,
}

impl Folder {
    fn required(self) -> &'static [&'static str] {
        const DARKOS_REQUIRED: &[&str] = &["start.sh", "RELEASE", "DARKOS-PORT", "bin/pocket-ui", "bin/pocket-core", "bin/pocket-fb"];
        // BaseOS: the hardware helpers in hwroot/ and the card's sound and system lists come only from this folder (the
        // host has none of its own under these names), so a package without one would start into a half-working device.
        const BASEOS_REQUIRED: &[&str] = &[
            "start.sh", "RELEASE", "BASEOS-PORT", "bin/pocket-ui", "bin/pocket-core", "bin/pocket-fb", "bin/brick-hw",
            "asoundrc", "es_systems.cfg",
            "hwroot/usr/bin/baseos-hdmi", "hwroot/usr/bin/baseos-suspend", "hwroot/usr/bin/brick-bluetooth",
            "hwroot/usr/bin/brick-bluetoothctl", "hwroot/usr/bin/brick-ssh", "hwroot/usr/bin/brick-syncthing",
            "hwroot/usr/bin/brick-tailscale", "hwroot/usr/bin/brightness", "hwroot/usr/bin/grim", "hwroot/usr/bin/nmcli",
            "hwroot/usr/bin/pactl", "hwroot/usr/bin/systemctl", "hwroot/usr/bin/tailscale", "hwroot/usr/bin/timedatectl",
            "hwroot/usr/bin/volume", "hwroot/usr/bin/wifictl",
        ];
        match self {
            Folder::Brick => &BRICK_REQUIRED,
            Folder::Darkos => DARKOS_REQUIRED,
            Folder::Baseos => BASEOS_REQUIRED,
        }
    }
    /// Whether a required file is a program that must be able to run (the start script, `bin/`, the hardware helpers).
    fn runs(self, file: &str) -> bool {
        self == Folder::Baseos && (file == "start.sh" || file.starts_with("bin/") || file.starts_with("hwroot/usr/bin/"))
    }

    /// The marker file and the refusal when it is missing or says something else.
    fn marker(self) -> Option<(&'static str, &'static str)> {
        match self {
            Folder::Brick => None,
            Folder::Darkos => Some(("DARKOS-PORT", "This update is not a dArkOS port. Nothing was changed.")),
            Folder::Baseos => Some(("BASEOS-PORT", "This update is not pocket-ui for BaseOS. Nothing was changed.")),
        }
    }
}

/// A regular file with an execute bit.
fn runnable(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(file).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// The first core the package's `es_systems.cfg` names (`<core>name</core>`) that its `cores/` folder lacks: the list and the
/// cores must come from the same package, or a system's default would be a core that is not there.
/// Uses the same `roxmltree` XML parser as `emu_choice` and returns an error when `es_systems.cfg` cannot be read or parsed.
/// When a delta upgrade skips byte-identical cores verified in both the tarball and `existing_app`, they are moved into
/// `staging` after validation (`plan.move_reused`), so a skipped core that is a real file with no symlink ancestors in
/// `existing_app` counts as present.
pub(super) fn missing_listed_core(
    staging: &Path,
    existing_app: Option<&Path>,
    delta: &super::brick_delta::Delta,
) -> Result<Option<String>, String> {
    if !super::brick_delta::real_file_within(staging, "es_systems.cfg") {
        return Err("The update's system list couldn't be read. Nothing was changed.".into());
    }
    let list = std::fs::read_to_string(staging.join("es_systems.cfg"))
        .map_err(|_| "The update's system list couldn't be read. Nothing was changed.".to_string())?;
    let doc = roxmltree::Document::parse(&list)
        .map_err(|_| "The update's system list is invalid. Nothing was changed.".to_string())?;
    for node in doc.descendants().filter(|n| n.has_tag_name("core")) {
        let name = node.text().unwrap_or("").trim();
        if name.is_empty() || name.contains(['/', '\\', '\0']) {
            return Ok(Some(name.to_string()));
        }
        let rel = format!("cores/{name}_libretro.so");
        let present = super::brick_delta::real_file_within(staging, &rel)
            || (delta.skips(&rel)
                && existing_app.is_some_and(|app| super::brick_delta::real_file_within(app, &rel)));
        if !present {
            return Ok(Some(name.to_string()));
        }
    }
    Ok(None)
}

/// The dArkOS port uses the same transactions and boot recovery as the Brick.
pub fn install_darkos(rel: &Release, manifest_url: &str, card: &Path, cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<(), String> {
    install_folder_with(&TOOLS, rel, manifest_url, card, cancel, progress,
        &|p| crate::starter::free_bytes(p), &crate::untar::unpack_file_throttled_skipping, Folder::Darkos)
}

/// pocket-ui on BaseOS (H700) uses the same transactions and boot recovery (deploy/brick/boot.sh is the card's
/// pocket-ui/start.sh there too).
pub fn install_baseos(rel: &Release, manifest_url: &str, card: &Path, cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<(), String> {
    install_folder_with(&TOOLS, rel, manifest_url, card, cancel, progress,
        &|p| crate::starter::free_bytes(p), &crate::untar::unpack_file_throttled_skipping, Folder::Baseos)
}

pub(super) fn install_folder_with(
    tools: &Tools, rel: &Release, manifest_url: &str, card: &Path, cancel: &Cancel,
    progress: &dyn Fn(u64), free: &dyn Fn(&Path) -> Option<u64>, unpack: Unpack, folder: Folder,
) -> Result<(), String> {
    let required = folder.required();
    cancel.boundary(super::CancelBoundary::Activation);
    if rel.version.is_empty() || rel.version.len() > 120 || rel.version.contains(['/', '\\', '\n', '\r', '\0']) {
        return Err("The update list names no usable version. Nothing was changed.".into());
    }
    let recovery = ["app/.asset-moves", "app/.restore-assets", "app.previous/.restore-assets"]
        .iter().any(|p| std::fs::symlink_metadata(card.join(p)).is_ok())
        || (!card.join("app/start.sh").is_file() && card.join("app.previous/.asset-moves").exists());
    if recovery {
        return Err("Restart the device to finish recovering the previous update before trying again.".into());
    }
    let (mut ram, tarball) = if folder == Folder::Baseos {
        (super::brick_io::Ram::on_card(card)?, super::brick_io::card_download_path(card, &rel.version))
    } else {
        (super::brick_io::Ram::new(card)?, super::brick_io::download_path(card, &rel.version))
    };
    ram.resume = Some(tarball.clone());
    // Earlier tries: another version's download goes; this version's stays to be resumed. A half unpacked folder is never reused.
    if let Ok(entries) = std::fs::read_dir(&ram.dir) {
        for e in entries.flatten() {
            if e.path() != tarball {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let have = std::fs::metadata(&tarball).map_or(0, |m| m.len()).min(rel.size);
    let needed = (rel.size - have) + rel.size.saturating_mul(BRICK_UNPACKED_FACTOR) + BRICK_SPARE;
    if let Some(avail) = free(card) {
        if avail < needed {
            return Err(card_full(needed - avail));
        }
    }
    ram.reserve(rel.size)?;
    // The changed parts are named inside the app archive: until it is read, the bar keeps room for them.
    cancel.more_files_may_follow();
    download_checked(tools, rel, manifest_url, &tarball, cancel, progress)?;
    let mut plan = super::brick_assets::fetch(tools, card, &tarball, &mut ram, manifest_url, cancel, progress, free)?;
    cancel.files_known(0);
    if cancel.is_cancelled() { return Err("Download cancelled.".into()); }
    // Every network child has exited before the first update write on the card, including changed components.
    let _idle = if folder == Folder::Baseos {
        super::brick_io::IdleIo::enter().ok()
    } else {
        Some(super::brick_io::IdleIo::enter().map_err(|e| e.to_string())?)
    };
    // What the running program folder already holds, byte for byte, is moved over later instead of being unpacked again.
    cancel.set_phase(super::WorkerPhase::CheckingAssets);
    plan.delta = super::brick_delta::plan(&tarball, card, required);
    cancel.set_phase(super::WorkerPhase::Unpacking);
    if folder != Folder::Baseos {
        let work = card.join(".update");
        std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
        if let Ok(entries) = std::fs::read_dir(&work) {
            for e in entries.flatten() { let _ = std::fs::remove_file(e.path()); }
        }
    }
    let staging = card.join("app.new");
    let _ = std::fs::remove_dir_all(&staging);
    let _ = std::fs::remove_dir_all(card.join("app.failed"));
    // Step 2 on the page: the tarball as it is read, then the changed parts (`Plan::stage`), in bytes on the card.
    let tarball_size = std::fs::metadata(&tarball).map_or(0, |m| m.len());
    cancel.work_begin(tarball_size + plan.staged_bytes());
    let unpacked = unpack(&tarball, &staging, BRICK_MAX_UNPACKED, &|path| plan.delta.skips(path), &|read| cancel.work_at(read.min(tarball_size)));
    let fail = |msg: String| {
        if !card.join("app/start.sh").is_file() && card.join("app.previous/.asset-moves").exists() {
            return Err(format!("{msg} Recovery will finish at the next start."));
        }
        if card.join("app/.asset-moves").exists() {
            if let Err(e) = plan.undo_moves(card, &staging) {
                // Leave the durable manifest and both trees for boot's idempotent recovery.
                return Err(format!("{msg} Recovery will finish at the next start: {e}"));
            }
        }
        let _ = std::fs::remove_dir_all(&staging);
        Err(msg)
    };
    match unpacked {
        Ok(_) => cancel.work_at(tarball_size),
        Err(crate::untar::Refused::Full) => {
            let _ = std::fs::remove_dir_all(&staging);
            // The download stays for the next try, once there is room.
            return Err(card_full(rel.size.saturating_mul(BRICK_UNPACKED_FACTOR)));
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tarball);
            return fail(e.to_string());
        }
    }
    let _ = std::fs::remove_file(&tarball);
    cancel.set_phase(super::WorkerPhase::Validating);
    if let Some(missing) = required.iter().find(|f| !staging.join(f).is_file()) {
        return fail(format!("The update is missing {missing}. Nothing was changed."));
    }
    if let Some(file) = required.iter().find(|f| folder.runs(f) && !runnable(&staging.join(f))) {
        return fail(format!("The update's {file} can't run. Nothing was changed."));
    }
    if folder == Folder::Baseos {
        match missing_listed_core(&staging, Some(&card.join("app")), &plan.delta) {
            Ok(None) => {}
            Ok(Some(core)) => {
                return fail(format!("The update is missing the {core} core its system list names. Nothing was changed."));
            }
            Err(err) => return fail(err),
        }
    }
    if let Some((marker, refusal)) = folder.marker() {
        if std::fs::read_to_string(staging.join(marker)).ok().as_deref() != Some("1\n") {
            return fail(refusal.into());
        }
    }
    if std::fs::read_to_string(staging.join("RELEASE")).map(|v| v.trim().to_string()).ok().as_deref() != Some(rel.version.as_str()) {
        return fail(format!("The update is not version {} inside. Nothing was changed.", rel.version));
    }
    if !Command::new("sh")
        .arg("-n")
        .arg(staging.join("start.sh"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
    {
        return fail("The update's start script is broken. Nothing was changed.".into());
    }
    for bin in ["pocket-ui", "pocket-core"] {
        let out = Command::new(staging.join("bin").join(bin)).arg("--version").output();
        if !out
            .as_ref()
            .is_ok_and(|o| o.status.success() && reports_version(&String::from_utf8_lossy(&o.stdout), bin, &rel.version))
        {
            return fail(format!("The new {bin} doesn't start on this device. Nothing was changed."));
        }
    }
    if let Err(e) = plan.stage(&staging, cancel) {
        return fail(e);
    }
    if cancel.is_cancelled() {
        return fail("Download cancelled.".into());
    }
    cancel.set_phase(super::WorkerPhase::MovingAssets);
    // Step 3 on the page: every part moved over, then every file of the new folder made durable.
    cancel.work_begin(plan.move_count() + crate::fsutil::count_files(&staging) + plan.moved_files(card));
    if let Err(e) = crate::cheat_download::preserve_legacy(card) { return fail(e); }
    if let Err(e) = plan.move_reused(card, &staging, cancel) { return fail(e); }
    cancel.set_phase(super::WorkerPhase::Flushing);
    // Make newly created parent directories and all moved assets durable BEFORE .ready can reach disk.
    if let Err(e) = crate::fsutil::sync_tree_with(&staging, &mut || cancel.work_add(1)) { return fail(e.to_string()); }
    crate::fsutil::sync_dir(card);
    // FAT's directory fsync can be unsupported; order .ready after all asset/directory metadata.
    crate::fsutil::flush_all();
    let ready = (|| -> std::io::Result<()> {
        let f = std::fs::File::create(staging.join(".ready"))?;
        f.sync_all()?;
        let pending = card.join("storage/pocket-ui");
        std::fs::create_dir_all(&pending)?;
        crate::fsutil::write_atomic(&pending.join("update-pending"), rel.version.as_bytes())
    })();
    if let Err(e) = ready {
        return fail(e.to_string());
    }
    // Everything written so far is on the card before the renames.
    crate::fsutil::flush_all();
    cancel.set_phase(super::WorkerPhase::Activating);
    if let Err(e) = switch_app(card, &staging, &|a, b| std::fs::rename(a, b)) { return fail(e); }
    crate::fsutil::flush_all();
    let _ = std::fs::remove_dir_all(&ram.dir);
    Ok(())
}

fn switch_app(card: &Path, staging: &Path, rename: &dyn Fn(&Path, &Path) -> std::io::Result<()>) -> Result<(), String> {
    let app = card.join("app");
    let previous = card.join("app.previous");
    let _ = std::fs::remove_dir_all(&previous);
    if app.exists() {
        if let Err(e) = rename(&app, &previous) {
            let _ = std::fs::remove_file(card.join("storage/pocket-ui/update-pending"));
            return Err(format!("Couldn't switch to the new version: {e}. Nothing was changed."));
        }
        crate::fsutil::sync_dir(card);
    }
    if let Err(e) = rename(staging, &app) {
        // Put the running version back; if even that fails, boot.sh takes app.previous back at the next start.
        if rename(&previous, &app).is_ok() {
            crate::fsutil::sync_dir(card);
            let _ = std::fs::remove_file(card.join("storage/pocket-ui/update-pending"));
        }
        return Err(format!("Couldn't switch to the new version: {e}."));
    }
    crate::fsutil::sync_dir(card);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_activation_and_failed_restore_keep_assets_and_health_marker_for_boot() {
        let dir = crate::testutil::TestDir::new("brick-double-rename-failure");
        let card = &*dir;
        for d in ["app", "app.new/cores", "storage/pocket-ui"] { std::fs::create_dir_all(card.join(d)).unwrap(); }
        for (p, data) in [("app/start.sh", "exit 0\n"), ("app/RELEASE", "1"), ("app/.asset-moves", "cores/core.so\n"),
            ("app.new/start.sh", "exit 76\n"), ("app.new/RELEASE", "2"), ("app.new/.ready", ""),
            ("app.new/cores/core.so", "original core"), ("storage/pocket-ui/update-pending", "2")] {
            std::fs::write(card.join(p), data).unwrap();
        }
        std::fs::write(card.join("start.sh"), include_bytes!("../../deploy/brick/boot.sh")).unwrap();
        let count = std::cell::Cell::new(0);
        let rename = |a: &Path, b: &Path| {
            count.set(count.get() + 1);
            if count.get() == 1 { std::fs::rename(a, b) } else { Err(std::io::Error::other("card write failed")) }
        };
        assert!(switch_app(card, &card.join("app.new"), &rename).is_err());
        assert!(card.join("app.new/cores/core.so").exists());
        assert_eq!(std::fs::read(card.join("storage/pocket-ui/update-pending")).unwrap(), b"2");
        // Startup finishes the interrupted swap, sees the new version fail, and restores the full old version.
        assert!(Command::new("sh").arg(card.join("start.sh")).env("BRICK_DATA", card).status().unwrap().success());
        assert_eq!(std::fs::read(card.join("app/RELEASE")).unwrap(), b"1");
        assert_eq!(std::fs::read(card.join("app/cores/core.so")).unwrap(), b"original core");
        assert!(!card.join("storage/pocket-ui/update-pending").exists());
    }
}
