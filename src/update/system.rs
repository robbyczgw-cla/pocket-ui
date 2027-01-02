//! BaseOS owns both slots. Only a verified, explicitly requested update may reach
//! its boot scanner. The games card is always a read-only source here.
use super::{Cancel, Release, WorkerPhase, card};
use crate::fsutil::dirfd::{self, DirFd};
use crate::update_channel::{SystemFeed, system_number};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

mod archive;

const STORAGE: &str = "pocket-ui/storage/pocket-ui";
const STATE: &str = "data/pocket-ui-system";
const SECTORS: u64 = 1048576;
const MAX_SIZE: u64 = 544 << 20;
const LAYOUT: &str = "This card has no compatible system slots.";
const DATA: &str = "The system needs a writable data partition with 24 MB free.";
const LOADER: &str = "The boot loader could not be verified.";
const TRIAL: &str = "Finish the previous update first.";
const SPACE: &str = "Free up space on the system card and try again.";
const REFUSED: &str = "BaseOS could not select this update.";
const FAILED: &str = "The system update did not finish. You can try again.";
const BACK: &str = "Your handheld went back to the previous system because the new one failed to start.";
pub const LOW: &str = "Charge to 50% or plug in the charger, then try again.";
pub const UNKNOWN: &str = "Battery level unknown. Plug in the charger and try again.";

type Check<T> = Result<T, &'static str>;

pub(super) fn model(target: &str) -> Option<&'static str> {
    Some(match target {
        "rg28xx" => "RG28XX", "rg34xx" => "RG34XX", "rg34xxsp" => "RG34XX SP",
        "rg35xxh" => "RG35XX H", "rg35xxplus" => "RG35XX Plus / 2024",
        "rg35xxpro" => "RG35XX Pro", "rg35xxsp" => "RG35XX SP",
        "rg40xxh" => "RG40XX H", "rg40xxv" => "RG40XX V",
        "rgcubexx" => "RG CubeXX", "rgsp" => "RG-SP", _ => return None,
    })
}

pub fn short(version: &str) -> &str {
    if version.matches('.').count() == 3 { version.rsplit_once('.').unwrap().0 } else { version }
}

fn ours(version: &str, build: &str) -> bool {
    system_number(version).is_some_and(|[x,y,z,n]| n > 0 && build == format!("v{x}.{y}.{z}-pocket.{n}"))
}

fn digest(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn field<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let mut values = s.lines().filter_map(|line| line.strip_prefix(key)?.strip_prefix('='));
    let value = values.next()?;
    (!value.is_empty() && values.next().is_none()).then_some(value)
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
struct Identity {
    target: String,
    version: String,
    build: String,
    image_sha256: String,
    native_generation: String,
    min_app: String,
    from: Vec<String>,
}

impl Identity {
    fn valid(&self) -> bool {
        model(&self.target).is_some() && ours(&self.version, &self.build)
            && digest(&self.image_sha256) && digest(&self.native_generation)
            && self.native_generation.bytes().any(|b| b != b'0')
            && system_number(&self.min_app).is_some()
            && self.from.iter().all(|v| system_number(v).is_some())
    }

    fn name(&self) -> String { format!("pocket-ui-system-{}-{}.bosupd", self.version, self.target) }
}

#[derive(Clone, Debug)]
pub struct Offer {
    id: Identity,
    release: Release,
    source: Option<PathBuf>,
}

impl Offer {
    pub fn version(&self) -> &str { &self.id.version }
    pub fn size(&self) -> u64 { self.release.size }
    pub fn vertical(&self) -> bool { self.id.target == "rg40xxv" }
    pub fn notes(&self) -> &str { &self.release.notes }
}

struct Running { version: String, build: String, target: String }

fn running(root: &Path) -> Option<Running> {
    let s = fs::read_to_string(root.join("etc/baseos-release")).ok()?;
    if field(&s,"BASEOS_PLATFORM")? != "h700" { return None; }
    let version = field(&s,"BASEOS_VERSION")?;
    system_number(version)?;
    let target = field(&s,"BASEOS_TARGET")?;
    model(target)?;
    Some(Running { version: version.into(), build: field(&s,"BASEOS_BUILD")?.into(), target: target.into() })
}

pub(crate) fn version_at(root: &Path) -> Option<String> { Some(running(root)?.version) }

pub fn running_version() -> Option<&'static str> {
    static VERSION: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    VERSION.get_or_init(|| crate::device::baseos_host().then(|| version_at(Path::new("/"))).flatten()).as_deref()
}

#[derive(Clone, Copy, PartialEq)]
enum Command { Geometry, Status, Reboot }

fn execute(_: &Path, command: Command) -> Option<String> {
    let mut cmd = match command {
        Command::Geometry => {
            let mut c = std::process::Command::new("/usr/sbin/gptslot");
            c.args(["/dev/mmcblk0", "geometry"]);
            c
        }
        Command::Status => {
            let mut c = std::process::Command::new("/usr/sbin/baseos-update");
            c.arg("status");
            c
        }
        Command::Reboot => {
            let mut c = std::process::Command::new("systemctl");
            c.arg("reboot");
            c
        }
    };
    let out = cmd.output().ok()?;
    out.status.success().then(|| String::from_utf8(out.stdout).ok()).flatten()
}

pub(super) struct Host {
    root: PathBuf,
    card: PathBuf,
    app: &'static str,
    key: [u8;32],
    run: fn(&Path, Command) -> Option<String>,
    free: fn(&Path) -> Option<u64>,
    flush: fn(&File) -> io::Result<()>,
}

fn writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && m.mode() & 0o222 != 0) { return false; }
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return false };
    // SAFETY: path is a NUL-terminated string for the duration of access.
    unsafe { libc::access(path.as_ptr(), libc::W_OK | libc::X_OK) == 0 }
}

fn absent(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

impl Host {
    fn supported(target: card::Target, android: bool) -> bool {
        target == card::Target::Baseos && !android && cfg!(target_os = "linux")
    }

    pub(super) fn current() -> Option<Self> {
        if !Self::supported(card::Target::here(), crate::device::android_profile()) { return None; }
        let folder = PathBuf::from(std::env::var_os("POCKETUI_BRICK_CARD")?);
        if folder != Path::new("/mnt/sdcard/pocket-ui") { return None; }
        Some(Self { root: "/".into(), card: folder.parent()?.into(), app: super::app_version(),
            key: crate::signed_data::PUBLIC_KEY, run: execute, free: crate::starter::free_bytes, flush: File::sync_all })
    }

    fn state(&self, name: &str) -> PathBuf { self.root.join(STATE).join(name) }
    fn storage(&self) -> PathBuf { self.card.join(STORAGE).join("system") }
    fn pending(&self) -> bool { !absent(&self.card.join(STORAGE).join("update-pending")) }

    fn history(&self, sha: &str) -> Check<bool> {
        match fs::read_to_string(self.root.join("data/update/history")) {
            Ok(s) => Ok(s.lines().any(|l| l.split_whitespace().next() == Some(sha))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(_) => Err(DATA),
        }
    }

    // The boot guard can recover a trial only when the system card owns this path.
    fn on_tf1(&self) -> bool {
        let Ok(mounts) = fs::read_to_string(self.root.join("proc/mounts")) else { return false };
        let mut sources = mounts.lines().filter_map(|line| {
            let mut fields = line.split_whitespace();
            let source = fields.next()?;
            (fields.next()? == "/mnt/sdcard").then_some(source)
        });
        sources.next() == Some("/dev/mmcblk0p7") && sources.next().is_none()
    }

    fn eligible(&self, id: &Identity) -> Check<Running> {
        if !self.on_tf1() { return Err(REFUSED); }
        let old = running(&self.root).ok_or(REFUSED)?;
        if !id.valid() || old.target != id.target
            || !(id.from.contains(&old.version) || ours(&old.version, &old.build))
            || system_number(&id.version) <= system_number(&old.version)
            || super::newer(&id.min_app, self.app)
            || !(self.root.join("usr/share/baseos/pocket-cards.sh").is_file() || self.root.join("data/pocket-seed/installed").exists())
            || !absent(&self.state(&format!("blocked-{}", id.image_sha256)))
            || self.history(&id.image_sha256)? { return Err(REFUSED); }
        if self.pending() || !absent(&self.state("trial")) { return Err(TRIAL); }
        Ok(old)
    }

    #[cfg(any(test, feature = "brick"))]
    fn offer(&self, feed: &SystemFeed) -> Option<Offer> {
        if !feed.verified() { return None; }
        let target = running(&self.root)?.target;
        let offer = Self::for_target(feed, target)?;
        self.eligible(&offer.id).ok()?;
        Some(offer)
    }

    fn for_target(feed: &SystemFeed, target: String) -> Option<Offer> {
        let entry = feed.targets.get(&target)?;
        let id = Identity { target, version: feed.version.clone(), build: feed.build.clone(),
            image_sha256: entry.image_sha256.clone(), native_generation: entry.native_generation.clone(),
            from: feed.from.clone(), min_app: feed.min_app.clone() };
        if !digest(&entry.sha256) || !(1..=MAX_SIZE).contains(&entry.size) || entry.mirrors.len() > 3
            || std::iter::once(&entry.url).chain(&entry.mirrors).any(|s| s.is_empty() || (s.contains("://") && !s.starts_with("https://"))) {
            return None;
        }
        let release = Release { version: id.version.clone(), url: entry.url.clone(), mirrors: entry.mirrors.clone(),
            preferred_sources: vec![], size: entry.size, sha256: entry.sha256.clone(), notes: feed.notes.clone() };
        Some(Offer { id, release, source: None })
    }

    pub(super) fn inspect(&self, path: &Path, file: File) -> Result<Option<Offer>, String> {
        let offer = archive::verify(file, &self.key, None)?;
        if path.file_name() != Some(offer.id.name().as_ref()) { return Err(card::INCOMPLETE.into()); }
        let Some(old) = running(&self.root) else { return Ok(None) };
        if old.target != offer.id.target {
            return Err(format!("This file is for the {}.", model(&offer.id.target).ok_or(card::INCOMPLETE)?));
        }
        Ok(self.eligible(&offer.id).is_ok().then(|| Offer { source: Some(path.into()), ..offer }))
    }

    fn power(&self) -> Check<()> {
        let sys = self.root.join("sys/class/power_supply");
        let read = |p: &str| fs::read_to_string(sys.join(p)).ok().map(|s| s.trim().to_owned());
        if ["axp2202-usb/online", "axp2202-ac/online"].iter().any(|p| read(p).as_deref() == Some("1")) {
            return Ok(());
        }
        match read("axp2202-battery/capacity").and_then(|s| s.parse::<u8>().ok()) {
            Some(50..=100) => Ok(()), Some(0..=49) => Err(LOW), _ => Err(UNKNOWN),
        }
    }

    fn generation(&self, path: &str) -> Check<Option<String>> {
        let path = self.root.join(path);
        if absent(&path) { return Ok(None); }
        let raw: [u8;32] = fs::read(path).map_err(|_| LOADER)?.try_into().map_err(|_| LOADER)?;
        Ok(Some(raw.iter().map(|b| format!("{b:02x}")).collect()))
    }

    fn gates(&self, offer: &Offer, required: u64) -> Check<(Running, String)> {
        self.power()?;
        let running = self.eligible(&offer.id)?;
        if !absent(&self.root.join("data/update/state")) { return Err(TRIAL); }
        let layout = (self.run)(&self.root, Command::Geometry).ok_or(LAYOUT)?;
        if field(&layout, "SLOT_SECTORS").and_then(|s| s.parse::<u64>().ok()) != Some(SECTORS)
            || !matches!(field(&layout, "SLOT_ACTIVE"), Some("A" | "B"))
            || field(&layout, "SLOT_INACTIVE_START").and_then(|s| s.parse::<u64>().ok()).is_none() {
            return Err(LAYOUT);
        }
        let mounts = fs::read_to_string(self.root.join("proc/mounts")).map_err(|_| DATA)?;
        let mut data = mounts.lines().map(|line| line.split_whitespace().collect::<Vec<_>>())
            .filter(|f| f.get(1) == Some(&"/data"));
        let mount = data.next().ok_or(DATA)?;
        if data.next().is_some() || mount[0] != "/dev/mmcblk0p6" || mount.get(2) != Some(&"ext4")
            || !mount.get(3).is_some_and(|o| o.split(',').any(|v| v == "rw"))
            || !writable(&self.root.join("data"))
            || (self.free)(&self.root.join("data")).ok_or(DATA)? < 24 << 20 { return Err(DATA); }
        let state = self.root.join(STATE);
        if !absent(&state) && !writable(&state) { return Err(DATA); }
        let installed = self.generation("etc/baseos/native-generation")?;
        if let Some(active) = self.generation("sys/firmware/devicetree/base/chosen/baseos,native-boot")? {
            if installed.as_ref() != Some(&active) { return Err(LOADER); }
        }
        if (self.free)(&self.card).ok_or(SPACE)? < required + (32 << 20) { return Err(SPACE); }
        Ok((running, installed.unwrap_or_default()))
    }
}

#[cfg(feature = "brick")]
pub(super) fn select(mut feed: SystemFeed) -> Option<SystemFeed> {
    feed.selected = Some(Host::current()?.offer(&feed)?.id.target);
    Some(feed)
}

/// The worker has checked eligibility. Painting needs no device reads.
pub fn network(feed: &SystemFeed) -> Option<Offer> {
    if !feed.verified() { return None; }
    Host::for_target(feed, feed.selected.clone()?)
}
pub fn check_power() -> Check<()> { Host::current().ok_or(REFUSED)?.power() }

fn safe_open(path: &Path) -> Check<File> {
    let dir = DirFd::open_path_no_follow(path.parent().ok_or(card::INCOMPLETE)?).map_err(|_| card::INCOMPLETE)?;
    dir.open_file_read(path.file_name().ok_or(card::INCOMPLETE)?).map(|p| p.0).map_err(|_| card::INCOMPLETE)
}

fn selected(status: &str, expected: &Path) -> bool {
    let mut candidate = None;
    for line in status.lines() {
        if let Some(path) = line.strip_prefix("payload: ") { candidate = Some(path); }
        if line.trim() == "WILL APPLY on the next boot" {
            return candidate.is_some() && candidate == expected.to_str();
        }
    }
    false
}

fn remove(path: &Path) -> Check<()> {
    match fs::remove_file(path) {
        Ok(()) => sync(path.parent().ok_or(FAILED)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(FAILED),
    }
}

fn sync(dir: &Path) -> Check<()> { File::open(dir).and_then(|d| d.sync_all()).map_err(|_| FAILED) }

fn cancelled(cancel: &Cancel) -> Check<()> {
    if cancel.is_cancelled() { Err("Download cancelled.") } else { Ok(()) }
}

#[derive(Debug)]
pub enum Outcome { Restart(Offer), Message(String) }

impl Host {
    fn boot_id(&self) -> Check<String> {
        let id = fs::read_to_string(self.root.join("proc/sys/kernel/random/boot_id")).map_err(|_| FAILED)?;
        let id = id.trim();
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') { return Err(FAILED); }
        Ok(id.into())
    }

    fn part(&self, sha: &str) -> PathBuf { self.storage().join(format!("{sha}.part")) }

    fn note(&self, offer: &Offer, old: &Running, generation: &str, boot: &str) -> Check<()> {
        let id = &offer.id;
        let text = format!(concat!(
            "version={}\nbuild={}\nimage-sha256={}\nprevious-version={}\nprevious-build={}\n",
            "previous-generation={}\npayload=0-{}\nboot-id={}\nstarts=0\nsha256={}\n"),
            id.version, id.build, id.image_sha256, old.version, old.build, generation, id.name(), boot, offer.release.sha256);
        remove(&self.state("rolled-back"))?;
        crate::fsutil::write_atomic(&self.state("trial"), text.as_bytes()).map_err(|_| DATA)?;
        sync(&self.root.join(STATE))?;
        sync(&self.root.join("data"))
    }

    fn retrieve(&self, offer: &Offer, part: &Path, cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<(), String> {
        if !absent(part) && safe_open(part)?.metadata().map_err(|_| FAILED)?.nlink() != 1 { return Err(FAILED.into()); }
        if let Some(source) = &offer.source {
            if source == part { return Ok(()); }
            let mut reader = safe_open(source)?;
            remove(part)?;
            let mut dst = File::create_new(part).map_err(|_| SPACE)?;
            let mut buf = vec![0;128 << 10];
            let mut done = 0;
            cancel.set_phase(WorkerPhase::Downloading);
            while done < offer.size() {
                cancelled(cancel)?;
                let n = buf.len().min((offer.size() - done) as usize);
                reader.read_exact(&mut buf[..n]).map_err(|_| card::INCOMPLETE)?;
                dst.write_all(&buf[..n]).map_err(|_| SPACE)?;
                done += n as u64;
                progress(done);
            }
        } else {
            super::download_checked(&super::TOOLS, &offer.release, "", part, cancel, progress)?;
        }
        Ok(())
    }

    fn read_back(&self, file: File, offer: &Offer, cancel: &Cancel) -> Check<()> {
        if file.metadata().map_err(|_| FAILED)?.len() != offer.size() { return Err(card::INCOMPLETE); }
        let got = archive::verify(file, &self.key, Some(cancel))?;
        if got.id != offer.id || got.release.sha256 != offer.release.sha256 { return Err(card::INCOMPLETE); }
        Ok(())
    }

    /// `data`: pocket-ui's data folder, whose logs say that this boot ends on purpose.
    fn install(&self, offer: &Offer, data: &Path, cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<(), String> {
        cancelled(cancel)?;
        let part = self.part(&offer.release.sha256);
        let staged = self.card.join(format!("0-{}", offer.id.name()));
        let boot = self.boot_id()?;
        let already_here = offer.source.as_ref() == Some(&part);
        self.gates(offer, if already_here { 0 } else { offer.size() })?;
        if !absent(&staged) { return Err(REFUSED.into()); }
        if let Some(path) = &offer.source {
            let input = safe_open(path)?;
            self.read_back(input, offer, cancel)?;
        }
        let card = DirFd::open_path_no_follow(&self.card).map_err(|_| DATA)?;
        let (storage, parents) = card.ensure_rel_dir(Path::new(STORAGE).join("system").as_path()).map_err(|_| DATA)?;
        dirfd::sync_dirs_checked(&storage, &parents).map_err(|_| DATA)?;
        self.retrieve(offer, &part, cancel, progress)?;
        cancelled(cancel)?;
        cancel.set_phase(WorkerPhase::CheckingDownload);
        let file = safe_open(&part)?;
        (self.flush)(&file).map_err(|_| FAILED)?;
        dirfd::drop_page_cache(&file);
        self.read_back(safe_open(&part)?, offer, cancel)?;
        let (old, generation) = self.gates(offer, 0)?;
        cancelled(cancel)?;
        cancel.set_phase(WorkerPhase::StagingSystem);
        if let Err(e) = self.note(offer, &old, &generation, &boot) {
            remove(&self.state("trial"))?;
            return Err(e.into());
        }
        let mut published = false;
        let result = (|| -> Check<()> {
            crate::exfat_rename::rename_no_replace_fallback(&part, &staged).map_err(|_| FAILED)?;
            published = true;
            (self.flush)(&File::open(&self.card).map_err(|_| FAILED)?).map_err(|_| FAILED)?;
            storage.sync_checked().map_err(|_| FAILED)?;
            let status = (self.run)(&self.root, Command::Status).ok_or(REFUSED)?;
            if !selected(&status, &staged) { return Err(REFUSED); }
            // Reopen by the boot scanner's actual path. Even a substitution during
            // status must fail before reboot, including a different signed file.
            self.read_back(safe_open(&staged)?, offer, cancel)?;
            if self.pending() || !absent(&self.root.join("data/update/state")) { return Err(TRIAL); }
            cancelled(cancel)?;
            self.power()?;
            // Like every other restart: the lists on the card, no wake alarm left armed, and the boot marked as ending on
            // purpose, or the new system's first start reports an unexpected shutdown.
            crate::fsutil::settle();
            let rtc = crate::auto_off::Rtc::from_env();
            crate::auto_off::disarm_before_power_off(&rtc, data, "system update");
            // BaseOS may kill the reboot helper while stopping card users.
            if (self.run)(&self.root, Command::Reboot).is_none()
                && !self.root.join("run/baseos-shutting-down").exists() {
                rtc.reopen();
                crate::logs::unmark_clean(data);
                return Err(FAILED);
            }
            Ok(())
        })();
        if result.is_err() {
            if published { self.withdraw(&staged, &part)?; }
            remove(&self.state("trial"))?;
        }
        result.map_err(String::from)
    }

    fn withdraw(&self, staged: &Path, part: &Path) -> Check<()> {
        if fs::rename(staged, part).is_err() { return remove(staged); }
        sync(&self.card)?;
        sync(&self.storage())
    }

    fn conclude(&self, presented: bool) -> Check<Option<Outcome>> {
        if !presented { return Ok(None); }
        let note = self.state("trial");
        if absent(&note) || !self.on_tf1() { return Ok(None); }
        let dir = DirFd::open_path_no_follow(&self.root.join(STATE)).map_err(|_| DATA)?;
        let bytes = dir.read_file_bounded("trial".as_ref(), 4096).map_err(|_| DATA)?;
        let text = String::from_utf8(bytes).map_err(|_| DATA)?;
        let get = |k| field(&text, k).unwrap_or("");
        let current = running(&self.root).ok_or(REFUSED)?;
        let sha = get("image-sha256");
        let version = get("version");
        let payload = format!("0-pocket-ui-system-{version}-{}.bosupd", current.target);
        if !ours(version, get("build")) || !digest(sha) || get("payload") != payload || get("boot-id").is_empty() {
            eprintln!("Ignoring an unrelated system trial");
            remove(&note)?;
            return Ok(None);
        }
        let staged = self.card.join(payload);
        let old = current.version == get("previous-version") && current.build == get("previous-build");
        let new = current.version == version && current.build == get("build");
        let marker = self.state("rolled-back");
        let result = if new {
            Some(Outcome::Message(format!("System updated to BaseOS {}.", short(version))))
        } else if get("boot-id") == self.boot_id()? {
            // Disarm before showing the question. Back, Later or leaving the page
            // cannot leave an update armed for some future restart.
            let hash = get("sha256");
            if !digest(hash) || !old {
                remove(&staged)?;
                Some(Outcome::Message(FAILED.into()))
            } else {
                let part = self.part(hash);
                if !absent(&staged) { self.withdraw(&staged, &part)?; }
                match safe_open(&part).and_then(|f| archive::verify(f, &self.key, None)) {
                    Ok(o) if o.release.sha256 == hash && o.id.image_sha256 == sha && o.id.version == version
                        && o.id.target == current.target => Some(Outcome::Restart(Offer { source: Some(part), ..o })),
                    _ => Some(Outcome::Message(FAILED.into())),
                }
            }
        } else if old {
            remove(&staged)?;
            let rolled = marker.try_exists().map_err(|_| DATA)? || self.history(sha)?;
            if rolled {
                crate::fsutil::write_atomic(&self.state(&format!("blocked-{sha}")), version.as_bytes()).map_err(|_| DATA)?;
                sync(&self.root.join(STATE))?;
            }
            Some(Outcome::Message(if rolled { BACK } else { FAILED }.into()))
        } else {
            eprintln!("System changed outside the recorded trial");
            None
        };
        // A failed card cleanup must never roll back a system that showed a picture.
        remove(&note)?;
        if new && remove(&staged).is_err() {
            eprintln!("BaseOS update confirmed, but could not clean up {}", staged.display());
        }
        if new && digest(get("sha256")) {
            if let Ok(storage) = DirFd::open_path_no_follow(&self.storage()) {
                let name = format!("{}.part",get("sha256"));
                if storage.open_file_read(name.as_ref()).is_ok() {
                    storage.unlink_file(name.as_ref()).map_err(|_| FAILED)?;
                    storage.sync_checked().map_err(|_| FAILED)?;
                }
            }
        }
        remove(&marker)?;
        Ok(result)
    }
}

pub fn install(offer: &Offer, data: &Path, cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<(), String> {
    Host::current().ok_or(REFUSED)?.install(offer, data, cancel, progress)
}

pub fn after_frame() -> Option<Outcome> {
    Host::current()?.conclude(super::frame_presented()).unwrap_or_else(|e| Some(Outcome::Message(e.into())))
}

#[cfg(test)]
mod tests;
