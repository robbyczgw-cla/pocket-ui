//! A raw optional pack described by the signed app, downloaded with the updater's transport and checks.
use super::*;

pub fn install(descriptor: &Path, destination: &Path, cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<(), String> {
    install_with(&TOOLS, descriptor, destination, cancel, progress)
}

pub const UNAVAILABLE: &str = "Cheats aren't available in this build. Try updating pocket-ui.";
const WRITE: &str = "Cheats couldn't be saved. Check free space on the SD card.";

/// Read on a worker: the description belongs to the signed app, never to a network catalogue.
pub fn description(descriptor: &Path) -> Result<Release, String> {
    let json = std::fs::read(descriptor).map_err(|_| UNAVAILABLE)?;
    if json.len() > 16 << 10 { return Err(UNAVAILABLE.into()); }
    let rel: Release = serde_json::from_slice(&json).map_err(|_| UNAVAILABLE)?;
    if rel.size == 0 || rel.size > 80_000_000 || rel.sha256.len() != 64 || !rel.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(UNAVAILABLE.into());
    }
    Ok(rel)
}

pub fn space_needed(size: u64) -> u64 { size.saturating_add(32 << 20) }

/// Explicitly replace an older database. The old pack remains usable until the checked final rename.
pub fn replace(descriptor: &Path, destination: &Path, cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<(), String> {
    install_checked(&TOOLS, descriptor, destination, cancel, progress)
}

fn install_with(tools: &Tools, descriptor: &Path, destination: &Path, cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<(), String> {
    if crate::cheat_download::installed(&[destination.to_path_buf()]) { return Ok(()); }
    install_checked(tools, descriptor, destination, cancel, progress)
}

fn install_checked(tools: &Tools, descriptor: &Path, destination: &Path, cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<(), String> {
    let rel = description(descriptor)?;
    let parent = destination.parent().ok_or(WRITE)?;
    std::fs::create_dir_all(parent).map_err(|_| WRITE)?;
    let part = destination.with_file_name(format!(".cheats-{}.part", rel.sha256.to_lowercase()));
    // Checkpointing makes a complete new card copy before replacing the old partial.
    if crate::starter::free_bytes(parent).is_some_and(|free| free < space_needed(rel.size)) { return Err(WRITE.into()); }
    transfer(tools, &rel, descriptor, &part, cancel, progress).map_err(|error| -> String {
        if error == DAMAGED { "The cheat download is damaged. Try again.".into() }
        else if error == CARD_WRITE { WRITE.into() }
        else if error == MEMORY { MEMORY.into() }
        else if cancel.is_cancelled() { "Cheat download stopped. Try again.".into() }
        else { crate::cheat_download::OFFLINE.into() }
    })?;
    if !crate::cheat_download::installed(std::slice::from_ref(&part)) {
        let _ = std::fs::remove_file(&part);
        return Err("The cheat download is damaged. Try again.".into());
    }
    std::fs::File::open(&part).and_then(|f| f.sync_all()).map_err(|_| WRITE)?;
    std::fs::rename(&part, destination).map_err(|_| WRITE)?;
    crate::fsutil::sync_dir(parent);
    Ok(())
}

const MEMORY: &str = "There isn't enough free memory for cheats. Close the game and try again.";

/// Where the cheats file is offered for the card (the same pack as the description's `url`).
pub const SITE: &str = "pocketui.xyz/cheats";
pub const CARD_NOTHING: &str = "No cheats file on the card. Put the cheats file from pocketui.xyz/cheats on the card, then look again.";
pub const CARD_DAMAGED: &str = "The cheats file on the card is incomplete or damaged. Copy it onto the card again. Nothing was installed.";

/// The cheats from the card, without a network: a `cheats-….pack` in one of `places` (`card::places`) whose size and
/// SHA-256 are the signed description's, copied in, checked again, published like a download, then removed from the card.
pub fn install_from_card(descriptor: &Path, destination: &Path, places: &[PathBuf], cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<(), String> {
    let rel = description(descriptor)?;
    let want = rel.sha256.to_lowercase();
    let mut files: Vec<PathBuf> = places.iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten()
        .filter(|e| { let n = e.file_name().to_string_lossy().to_lowercase(); n.starts_with("cheats") && n.ends_with(".pack") })
        .map(|e| e.path()).filter(|p| p.is_file()).collect();
    files.sort();
    if files.is_empty() { return Err(CARD_NOTHING.into()); }
    let the_pack = |f: &Path| std::fs::metadata(f).is_ok_and(|m| m.len() == rel.size) && store::sha256_file(f).is_ok_and(|h| h == want);
    let Some(file) = files.into_iter().find(|f| !cancel.is_cancelled() && the_pack(f)) else {
        return Err(if cancel.is_cancelled() { "Cheats weren't installed.".into() } else { CARD_DAMAGED.into() });
    };
    let parent = destination.parent().ok_or(WRITE)?;
    std::fs::create_dir_all(parent).map_err(|_| WRITE)?;
    if crate::starter::free_bytes(parent).is_some_and(|free| free < space_needed(rel.size)) { return Err(WRITE.into()); }
    let part = destination.with_file_name(format!(".cheats-{want}.part"));
    std::fs::copy(&file, &part).map_err(|_| WRITE)?;
    progress(rel.size);
    // The copy checked again before it is published, as a download's card copy is.
    if !the_pack(&part) || !crate::cheat_download::installed(std::slice::from_ref(&part)) {
        let _ = std::fs::remove_file(&part);
        return Err(CARD_DAMAGED.into());
    }
    std::fs::File::open(&part).and_then(|f| f.sync_all()).map_err(|_| WRITE)?;
    std::fs::rename(&part, destination).map_err(|_| WRITE)?;
    crate::fsutil::sync_dir(parent);
    if !super::card::remove_after_use(&file) {
        eprintln!("cheats: installed, but {} couldn't be removed from the card", file.display());
    }
    Ok(())
}

/// The same RAM/network/checkpoint order for small pinned optional game archives.
pub(crate) fn download_data(rel: &Release, part: &Path, cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<(), String> {
    transfer(&TOOLS, rel, Path::new("/"), part, cancel, progress)
}

fn transfer(tools: &Tools, rel: &Release, descriptor: &Path, part: &Path, cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<(), String> {
    let url = format!("file://{}", descriptor.display());
    #[cfg(feature = "brick")]
    {
        // Use a different RAM directory from app updates so neither cleanup can delete the other's files.
        let mut ram = super::brick_io::Ram::new(part)?;
        ram.reserve(rel.size).map_err(|_| MEMORY)?;
        let temp = ram.dir.join("cheats.pack");
        if part.exists() { std::fs::copy(part, &temp).map_err(|_| CARD_WRITE)?; }
        let result = download_checked(tools, rel, &url, &temp, cancel, progress);
        // curl has exited (also on cancellation). Checkpoint partial bytes without concurrent Wi-Fi/SD writes.
        if temp.is_file() {
            cancel.set_phase(WorkerPhase::SavingCheats);
            let checkpoint = part.with_extension("writing");
            crate::cheat_download::copy_to_card(&temp, &checkpoint).map_err(|_| CARD_WRITE)?;
            std::fs::rename(&checkpoint, part).map_err(|_| CARD_WRITE)?;
            crate::fsutil::sync_dir(part.parent().unwrap());
        } else if part.exists() {
            // A complete-but-damaged download has been discarded; don't retry its previous corrupt prefix.
            std::fs::remove_file(part).map_err(|_| CARD_WRITE)?;
        }
        result?;
        // Also check the card copy, before publishing it as usable offline data.
        if std::fs::metadata(part).map_or(0, |m| m.len()) != rel.size || store::sha256_file(part).map_err(|_| CARD_WRITE)? != rel.sha256.to_lowercase() {
            let _ = std::fs::remove_file(part);
            return Err(DAMAGED.into());
        }
        Ok(())
    }
    #[cfg(not(feature = "brick"))]
    download_checked(tools, rel, &url, part, cancel, progress)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    fn fixture(dir: &Path) -> (PathBuf, PathBuf, Vec<u8>, Release) {
        let bytes = crate::cheat_pack::build(&[("Nintendo - Game Boy", vec![("Tetris.cht".into(), b"cheat0_code = \"01\"\n".to_vec())])]);
        let source = dir.join("source.pack");
        std::fs::write(&source, &bytes).unwrap();
        let rel = Release { version: "1".into(), url: format!("file://{}", source.display()), mirrors: vec![], preferred_sources: vec![],
            sha256: store::sha256_hex(&bytes), size: bytes.len() as u64, notes: String::new() };
        let descriptor = dir.join("download.json");
        std::fs::write(&descriptor, serde_json::to_vec(&rel).unwrap()).unwrap();
        (descriptor, dir.join("storage/cht.pack"), bytes, rel)
    }

    #[test]
    fn optional_cheats_resume_verify_and_then_work_without_a_server() {
        let dir = TestDir::new("cheats-download");
        let (descriptor, dest, bytes, rel) = fixture(&dir);
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        let part = dest.with_file_name(format!(".cheats-{}.part", rel.sha256));
        std::fs::write(&part, &bytes[..19]).unwrap();
        let seen = std::sync::Mutex::new(Vec::new());
        install(&descriptor, &dest, &Cancel::new(), &|n| seen.lock().unwrap().push(n)).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), bytes);
        assert!(!part.exists());
        assert!(seen.lock().unwrap().contains(&(bytes.len() as u64)), "progress reaches the announced size");
        std::fs::remove_file(dir.join("source.pack")).unwrap();
        std::fs::remove_file(&descriptor).unwrap();
        install(&descriptor, &dest, &Cancel::new(), &|_| panic!("already installed: no download")).unwrap();
        assert!(crate::cheat_download::available(&[dest], "gb"));
    }

    /// No network (Wi-Fi off, or none): the pack from pocketui.xyz on the card, under the name the site gives it, is
    /// checked against the signed description, installed and removed from the card.
    #[test]
    fn the_cheats_file_on_the_card_is_checked_installed_and_removed() {
        let dir = TestDir::new("cheats-card");
        let (descriptor, dest, bytes, rel) = fixture(&dir);
        let card = dir.join("card");
        std::fs::create_dir_all(&card).unwrap();
        let file = card.join(format!("cheats-{}.pack", rel.sha256));
        std::fs::write(&file, &bytes).unwrap();
        std::fs::remove_file(dir.join("source.pack")).unwrap();
        install_from_card(&descriptor, &dest, &[dir.join("absent"), card.clone()], &Cancel::new(), &|_| {}).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), bytes);
        assert!(!file.exists(), "the file on the card is removed after a good install");
        assert!(crate::cheat_download::available(&[dest], "gb"));
    }

    #[test]
    fn a_damaged_or_missing_cheats_file_on_the_card_installs_nothing_and_says_why() {
        let dir = TestDir::new("cheats-card-bad");
        let (descriptor, dest, bytes, _) = fixture(&dir);
        let card = dir.join("card");
        std::fs::create_dir_all(&card).unwrap();
        assert_eq!(install_from_card(&descriptor, &dest, std::slice::from_ref(&card), &Cancel::new(), &|_| {}), Err(CARD_NOTHING.into()));
        let file = card.join("cheats-0123.pack");
        std::fs::write(&file, &bytes[..bytes.len() - 3]).unwrap();
        assert_eq!(install_from_card(&descriptor, &dest, std::slice::from_ref(&card), &Cancel::new(), &|_| {}), Err(CARD_DAMAGED.into()));
        assert!(!dest.exists());
        assert!(file.exists(), "a file that isn't ours stays where the player put it");
    }

    #[test]
    fn wrong_size_or_sha_never_publishes_the_pack() {
        for wrong_size in [true, false] {
            let dir = TestDir::new("cheats-bad-download");
            let (descriptor, dest, _, mut rel) = fixture(&dir);
            if wrong_size { rel.size += 1; } else { rel.sha256 = "0".repeat(64); }
            std::fs::write(&descriptor, serde_json::to_vec(&rel).unwrap()).unwrap();
            assert!(install(&descriptor, &dest, &Cancel::new(), &|_| {}).is_err());
            assert!(!dest.exists());
        }
    }

    #[test]
    fn explicit_update_keeps_old_codes_on_failure_and_replaces_them_only_after_verification() {
        let dir = TestDir::new("cheats-replace");
        let (descriptor, dest, bytes, mut rel) = fixture(&dir);
        install(&descriptor, &dest, &Cancel::new(), &|_| {}).unwrap();
        let newer = crate::cheat_pack::build(&[("Nintendo - Game Boy", vec![("Tetris.cht".into(),
            b"cheat0_code = \"02\"\ncheat1_code = \"03\"\n".to_vec())])]);
        std::fs::write(dir.join("source.pack"), &newer).unwrap();
        rel.size = newer.len() as u64;
        rel.sha256 = "0".repeat(64);
        std::fs::write(&descriptor, serde_json::to_vec(&rel).unwrap()).unwrap();
        assert!(replace(&descriptor, &dest, &Cancel::new(), &|_| {}).is_err());
        assert_eq!(std::fs::read(&dest).unwrap(), bytes, "old working database survives a corrupt update");
        rel.sha256 = store::sha256_hex(&newer);
        std::fs::write(&descriptor, serde_json::to_vec(&rel).unwrap()).unwrap();
        replace(&descriptor, &dest, &Cancel::new(), &|_| {}).unwrap();
        assert_eq!(std::fs::read(dest).unwrap(), newer);
    }

    #[test]
    fn offline_failure_keeps_partial_bytes_and_explains_wifi_once() {
        let dir = TestDir::new("cheats-offline");
        let (descriptor, dest, bytes, rel) = fixture(&dir);
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        let part = dest.with_file_name(format!(".cheats-{}.part", rel.sha256));
        std::fs::write(&part, &bytes[..19]).unwrap();
        let curl = dir.join("offline-curl");
        crate::testutil::write_executable(&curl, "#!/bin/sh\nexit 6\n");
        let tools = Tools { curl: curl.to_str().unwrap(), ..TOOLS };
        assert_eq!(install_with(&tools, &descriptor, &dest, &Cancel::new(), &|_| {}).unwrap_err(), crate::cheat_download::OFFLINE);
        assert_eq!(std::fs::read(part).unwrap(), bytes[..19]);
        assert!(!dest.exists());
    }
    #[cfg(feature = "brick")]
    #[test]
    fn cheat_network_output_stays_in_ram_until_curl_exits() {
        let dir = TestDir::new("cheats-network-separation");
        let (descriptor, dest, bytes, _) = fixture(&dir);
        let curl = dir.join("ram-curl");
        crate::testutil::write_executable(&curl, format!(r#"#!/bin/sh
while [ $# -gt 0 ]; do [ "$1" = -o ] && out=$2; url=$1; shift; done
case "$out" in /tmp/pocket-ui-update-*/cheats.pack) ;; *) exit 71;; esac
[ ! -e '{0}' ] || exit 72
cp "${{url#file://}}" "$out"
[ ! -e '{0}' ] || exit 73
"#, dest.display()));
        let tools = Tools { curl: curl.to_str().unwrap(), ..TOOLS };
        install_with(&tools, &descriptor, &dest, &Cancel::new(), &|_| {}).unwrap();
        assert_eq!(std::fs::read(dest).unwrap(), bytes);
    }

    #[test]
    fn missing_or_invalid_download_description_is_visible_and_never_installs() {
        let dir = TestDir::new("cheats-no-description");
        let (descriptor, dest, _, _) = fixture(&dir);
        for invalid in [None, Some("{}"), Some("{\"size\":0}")] {
            if let Some(body) = invalid { std::fs::write(&descriptor, body).unwrap(); }
            else { std::fs::remove_file(&descriptor).unwrap(); }
            let error = install(&descriptor, &dest, &Cancel::new(), &|_| {}).unwrap_err();
            assert!(error.contains("Try updating pocket-ui"), "{error}");
            assert!(!dest.exists());
        }
    }

    #[test]
    fn cancelling_checkpoints_partial_bytes_and_the_next_try_continues() {
        let dir = TestDir::new("cheats-cancel");
        let (descriptor, dest, bytes, rel) = fixture(&dir);
        let curl = dir.join("slow-curl");
        crate::testutil::write_executable(&curl, r#"#!/bin/sh
while [ $# -gt 0 ]; do [ "$1" = -o ] && out=$2; url=$1; shift; done
head -c 19 "${url#file://}" > "$out"
exec sleep 5
"#);
        let tools = Tools { curl: curl.to_str().unwrap(), ..TOOLS };
        let cancel = Cancel::new();
        let result = install_with(&tools, &descriptor, &dest, &cancel, &|n| if n > 0 { cancel.cancel(); });
        assert!(result.is_err());
        assert!(!dest.exists());
        let part = dest.with_file_name(format!(".cheats-{}.part", rel.sha256));
        assert_eq!(std::fs::read(part).unwrap(), bytes[..19]);
        install(&descriptor, &dest, &Cancel::new(), &|_| {}).unwrap();
        assert_eq!(std::fs::read(dest).unwrap(), bytes);
    }

    /// The line goes after 1 MiB; the next try asks through both redirects only for the rest.
    #[test]
    fn a_broken_download_goes_on_where_it_stopped_through_two_redirects() {
        use super::super::tests::{hit, real_curl, HopServer, Reply, HTTP_TOOLS};
        if !real_curl() {
            return;
        }
        const GOT: usize = 1 << 20;
        let mut n = 1u32;
        let noise: Vec<u8> = (0..GOT + 200_000).map(|_| { n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (n >> 24) as u8 }).collect();
        let bytes = crate::cheat_pack::build(&[("Nintendo - Game Boy", vec![("Tetris.cht".into(), b"cheat0_code = \"01\"\n".to_vec()), ("Noise.cht".into(), noise)])]);
        assert!(bytes.len() > GOT + 100_000, "{}", bytes.len());
        let server = HopServer::new(|base| vec![
            ("/updates/cheats.pack", Reply::Redirect(307, format!("{base}/releases/cheats.pack"))),
            ("/releases/cheats.pack", Reply::Redirect(302, format!("{base}/cdn/cheats.pack"))),
            ("/cdn/cheats.pack", Reply::Cut(GOT, bytes.clone())),
        ]);
        let dir = TestDir::new("cheats-two-redirects");
        let (descriptor, dest) = (dir.join("download.json"), dir.join("storage/cht.pack"));
        std::fs::write(&descriptor, serde_json::to_vec(&server.release("/updates/cheats.pack", &bytes)).unwrap()).unwrap();
        let hops = |from, status, sent| [hit("/updates/cheats.pack", from, 307, 0), hit("/releases/cheats.pack", from, 302, 0), hit("/cdn/cheats.pack", from, status, sent)];
        assert_eq!(install_with(&HTTP_TOOLS, &descriptor, &dest, &Cancel::new(), &|_| {}).unwrap_err(), crate::cheat_download::OFFLINE);
        assert_eq!(server.take_hits(), hops(None, 200, GOT));
        assert!(!dest.exists());
        install_with(&HTTP_TOOLS, &descriptor, &dest, &Cancel::new(), &|_| {}).unwrap();
        assert_eq!(server.take_hits(), hops(Some(GOT), 206, bytes.len() - GOT));
        assert_eq!(std::fs::read(&dest).unwrap(), bytes);
    }

    #[test]
    fn corrupt_resumed_prefix_is_replaced_by_a_verified_download() {
        let dir = TestDir::new("cheats-corrupt-prefix");
        let (descriptor, dest, bytes, rel) = fixture(&dir);
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(dest.with_file_name(format!(".cheats-{}.part", rel.sha256)), b"corrupt prefix").unwrap();
        install(&descriptor, &dest, &Cancel::new(), &|_| {}).unwrap();
        assert_eq!(std::fs::read(dest).unwrap(), bytes);
    }

}
