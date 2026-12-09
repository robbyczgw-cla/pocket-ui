//! Settings → System → Storage → **Card check**: does the system say anything is wrong with the card's file system?
//! Read-only, nothing is repaired here.
//!
//! Weeks of sleep, flat batteries and power cuts on an ext4 card can leave it with errors, and the first sign is often
//! "my games disappeared" or saves that don't write. Three cheap signs, all from the system:
//! - the mount is **read-only** (`/proc/mounts`; ext4 remounts itself read-only after a serious error),
//! - the file system's own **error count** (`/sys/fs/ext4/<device>/errors_count`, kept in the superblock),
//! - the kernel's log (`dmesg`): `EXT4-fs error`, `Remounting filesystem read-only`, `I/O error` on the card.
//!
//! None of them is a check of the card (a fsck on a computer is): "no errors seen" is not "healthy", and the page says
//! so. The reading runs on a thread (a process and a few small files); [`judge`] and the parsers are pure.

use std::path::Path;
use std::time::Duration;

/// What the signs add up to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    /// Writable, no error count, nothing in the log.
    Fine,
    /// The file system has recorded errors, or the log shows card errors.
    Errors,
    /// The card is mounted read-only: saves and states can't be written.
    ReadOnly,
    /// Nothing could be read (a desktop, the virtual device).
    Unknown,
}

/// What the kernel's log holds about the card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LogSigns {
    pub ext4_error: bool,
    pub remounted_read_only: bool,
    pub io_error: bool,
}

impl LogSigns {
    pub fn any(self) -> bool {
        self.ext4_error || self.remounted_read_only || self.io_error
    }
}

/// Everything that was read; None where it couldn't be.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub read_only: Option<bool>,
    pub error_count: Option<u64>,
    /// The kernel's log was read.
    pub log: Option<LogSigns>,
}

pub fn judge(f: Facts) -> Health {
    if f.read_only == Some(true) {
        Health::ReadOnly
    } else if f.error_count.is_some_and(|n| n > 0) || f.log.is_some_and(LogSigns::any) {
        Health::Errors
    } else if f.read_only.is_none() && f.error_count.is_none() && f.log.is_none() {
        Health::Unknown
    } else {
        Health::Fine
    }
}

/// The mount `path` lies on, from `/proc/mounts`: (device, read-only). The longest mount point wins, whatever is mounted
/// there, except an overlay: its writes go to the mount under it (ROCKNIX's Merged Storage puts `/storage/roms` over the
/// card's `/storage`), so that one is checked. None when the mount is no card: one without a device (a tmpfs data folder
/// in RAM) or the system's own squashfs image, which is read-only by design. A device mount further up never stands in
/// for a tmpfs: a writable RAM folder over the read-only system image is not a card that can't save. `path` as it is:
/// resolve symlinks first.
pub fn mount_of(mounts: &str, path: &Path) -> Option<(String, bool)> {
    let mut best: Option<(usize, String, String, bool)> = None;
    for line in mounts.lines() {
        let mut f = line.split_whitespace();
        let (Some(dev), Some(point), Some(fs), Some(opts)) = (f.next(), f.next(), f.next(), f.next()) else { continue };
        let point = unescape(point);
        if fs == "overlay" || !path.starts_with(&point) {
            continue;
        }
        // The same point mounted twice (a card put back over a gone one): the later line is the one on top.
        if best.as_ref().is_none_or(|(len, ..)| point.len() >= *len) {
            best = Some((point.len(), dev.to_string(), fs.to_string(), opts.split(',').any(|o| o == "ro")));
        }
    }
    best.filter(|(_, dev, fs, _)| dev.starts_with('/') && fs != "squashfs").map(|(_, dev, _, ro)| (dev, ro))
}

/// A mount point as `/proc/mounts` writes it, with a space, a tab, a newline and a backslash as `\040`, `\011`, `\012` and
/// `\134`.
fn unescape(point: &str) -> String {
    let b = point.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let code = b
            .get(i + 1..i + 4)
            .filter(|d| b[i] == b'\\' && d.iter().all(|c| (b'0'..=b'7').contains(c)))
            .map(|d| d.iter().fold(0u16, |n, c| n * 8 + u16::from(c - b'0')))
            .filter(|n| *n <= 255);
        match code {
            Some(n) => {
                out.push(n as u8);
                i += 4;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `path` with its symlinks resolved, so it is checked on the mount it really lies on; as it is when it can't be (gone).
fn resolved(path: &Path) -> std::path::PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Whether the games folder is on the card's own GAMES drive (docs/SD-IMAGE.md, "The GAMES drive"): `/storage/roms` mounted
/// from an exFAT partition of the disk `/storage` is on. A games card in the second slot is another disk, and an ordinary
/// card has its games in STORAGE, so neither counts. Goes by the mount, not the label: this is the drive pocket-ui uses.
pub fn roms_on_games_drive(mounts: &str) -> bool {
    let of = |point: &str| mounts.lines().rev().find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.len() >= 3 && f[1] == point).then(|| (f[0].to_string(), f[2].to_string()))
    });
    let (Some((storage, _)), Some((roms, fs))) = (of("/storage"), of("/storage/roms")) else { return false };
    let disk = |dev: &str| disk_of(device_name(dev)).to_string();
    fs == "exfat" && roms != storage && disk(&roms) == disk(&storage)
}

/// [`roms_on_games_drive`] of this start, read once: the mounts are settled before pocket-ui runs, and pages ask while painting.
pub fn games_drive() -> bool {
    static ON_IT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON_IT.get_or_init(|| std::fs::read_to_string("/proc/mounts").is_ok_and(|m| roms_on_games_drive(&m)))
}

/// Whether `/storage/roms` comes from the STORAGE partition of another flashed image (a second card that still holds ROCKNIX
/// or pocket-ui: its small ext4 p2, a few dozen MB, is what the shelf then reads). `label_of` gives a device's label. Two
/// flashed cards carry the same labels, so "STORAGE and not the running system's /storage" covers that case too.
pub fn roms_on_system_image(mounts: &str, label_of: impl Fn(&str) -> Option<String>) -> bool {
    let of = |point: &str| mounts.lines().rev().find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.len() >= 2 && f[1] == point && f[0].starts_with('/')).then(|| f[0].to_string())
    });
    let (Some(storage), Some(roms)) = (of("/storage"), of("/storage/roms")) else { return false };
    roms != storage && label_of(&roms).is_some_and(|l| l == "STORAGE")
}

static IMAGE_CARD_FORCED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// For a snapshot of the pages with such a card in.
pub fn set_image_card(on: bool) {
    IMAGE_CARD_FORCED.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// [`roms_on_system_image`] of this start, read once (labels from `/dev/disk/by-label`): pages ask while painting.
pub fn image_card() -> bool {
    static ON_IT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    IMAGE_CARD_FORCED.load(std::sync::atomic::Ordering::Relaxed)
        || *ON_IT.get_or_init(|| {
            let label_of = |dev: &str| {
                let want = std::fs::canonicalize(dev).ok()?;
                std::fs::read_dir("/dev/disk/by-label").ok()?.flatten().find_map(|e| {
                    (std::fs::canonicalize(e.path()).ok()? == want).then(|| e.file_name().to_string_lossy().replace("\\x20", " "))
                })
            };
            std::fs::read_to_string("/proc/mounts").is_ok_and(|m| roms_on_system_image(&m, label_of))
        })
}

/// What Add games and Home's "No games yet" say then.
pub const IMAGE_CARD_NOTE: &str = "The second card holds a system image, so only its small space is used. Take it out, or format it for games.";

/// "mmcblk0p2" from "/dev/mmcblk0p2".
fn device_name(dev: &str) -> &str {
    dev.rsplit('/').next().unwrap_or(dev)
}

/// "mmcblk0" from "mmcblk0p2" (and "sda" from "sda1"): the disk a partition is on.
fn disk_of(part: &str) -> &str {
    if let Some(i) = part.rfind('p') {
        let digits = &part[i + 1..];
        if (part.starts_with("mmcblk") || part.starts_with("nvme")) && i > 0 && !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            return &part[..i];
        }
    }
    part.trim_end_matches(|c: char| c.is_ascii_digit())
}

/// What the kernel's log says about `device` ("mmcblk0p2"; None: any device).
pub fn log_signs(log: &str, device: Option<&str>) -> LogSigns {
    let mut signs = LogSigns::default();
    for line in log.lines() {
        if let Some(d) = device {
            if !line.contains(d) && !line.contains(disk_of(d)) {
                continue;
            }
        }
        if line.contains("EXT4-fs error") {
            signs.ext4_error = true;
        }
        if line.contains("Remounting filesystem read-only") {
            signs.remounted_read_only = true;
        }
        if line.contains("I/O error") && line.contains("mmcblk") {
            signs.io_error = true;
        }
    }
    signs
}

/// The file system's error count: the text of `errors_count`.
pub fn parse_count(text: &str) -> Option<u64> {
    text.trim().parse().ok()
}

/// Reads the signs for the card `path` lies on. `root`: "/" (a made-up tree in tests); `log`: the kernel's log if it
/// could be read.
pub fn read_at(root: &Path, path: &Path, log: Option<&str>) -> Health {
    let mounts = std::fs::read_to_string(root.join("proc/mounts")).ok();
    let mount = mounts.as_deref().and_then(|m| mount_of(m, path));
    let device = mount.as_ref().map(|(d, _)| device_name(d).to_string());
    let error_count = device
        .as_deref()
        .and_then(|d| std::fs::read_to_string(root.join("sys/fs/ext4").join(d).join("errors_count")).ok())
        .and_then(|t| parse_count(&t));
    judge(Facts {
        read_only: mount.as_ref().map(|(_, ro)| *ro),
        error_count,
        log: log.map(|l| log_signs(l, device.as_deref())),
    })
}

/// Whether any of `paths` lies on a mount that is read-only now (`/proc/mounts`): ext4 remounts itself so after a serious
/// error, and from then on no save reaches the card. Only a card counts (`mount_of`), each path with its symlinks resolved.
pub fn read_only_now(mounts: &str, paths: &[&Path]) -> bool {
    paths.iter().any(|p| mount_of(mounts, &resolved(p)).is_some_and(|(_, ro)| ro))
}

/// The shelf's card, once a run, when pocket-ui's own folder or the games' is read-only (`App::storage_check`): what it
/// means, that the saves are still there, and (A, `notice::Go::Web`) the way to copy them off first.
pub const READ_ONLY_NOTICE: &str = "The SD card can't save new progress right now. Your existing saves are still safe on it.";

/// The real card (call it from a thread): `dmesg` has three seconds.
pub fn read(path: &Path) -> Health {
    let log = crate::proc::run_with_timeout(&mut std::process::Command::new("dmesg"), Duration::from_secs(3))
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    let real = resolved(path);
    let path: &Path = &real;
    read_at(Path::new("/"), path, log.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    const MOUNTS: &str = "proc /proc proc rw,nosuid 0 0\n/dev/mmcblk0p1 /flash vfat rw,relatime 0 0\n/dev/mmcblk0p2 /storage ext4 rw,noatime 0 0\n";
    const MOUNTS_RO: &str = "/dev/mmcblk0p2 /storage ext4 ro,noatime,errors=remount-ro 0 0\n";

    /// 0.9 (#9): the folder pocket-ui writes to is on a mount that went read-only; the system's own read-only image
    /// and the other mounts don't count.
    #[test]
    fn a_card_that_went_read_only_is_seen_by_the_mount_of_the_folders_written_to() {
        let data = Path::new("/storage/.config/pocket-ui");
        let roms = Path::new("/storage/roms");
        let root_ro = "/dev/loop0 / squashfs ro 0 0\n";
        assert!(!read_only_now(&format!("{root_ro}{MOUNTS}"), &[data, roms]), "the system image is read-only by design");
        assert!(read_only_now(&format!("{root_ro}{MOUNTS_RO}"), &[data, roms]));
        let games_ro = format!("{MOUNTS}/dev/mmcblk1p1 /storage/roms exfat ro,relatime 0 0\n");
        assert!(read_only_now(&games_ro, &[data, roms]), "the games card went read-only");
        assert!(!read_only_now(&games_ro, &[data]), "only the folders asked about");
        assert!(!read_only_now("", &[data]), "nothing readable: nothing said");
        // A games card put back over the mount of the one that went: the one on top counts.
        let stacked = format!("{MOUNTS}/dev/mmcblk1p1 /storage/roms exfat ro 0 0\n/dev/mmcblk1p1 /storage/roms exfat rw 0 0\n");
        assert!(!read_only_now(&stacked, &[roms]));
    }

    /// A data folder in RAM (a tmpfs, as tests and RAM setups use) over ROCKNIX's read-only squashfs system image is no
    /// card that can't save: the mount it really lies on counts, the longest mount point, never a device mount further
    /// up. A real card that went read-only is still said, also under a bind mount, a mount point with a space, or a
    /// symlinked folder.
    #[test]
    fn only_a_card_is_called_read_only_never_a_ram_folder_over_the_system_image() {
        let root_ro = "/dev/loop0 / squashfs ro,relatime 0 0\n";
        let tmpfs = "tmpfs /tmp tmpfs rw,nosuid,nodev 0 0\n";
        let ram = Path::new("/tmp/pocket-ui-data-4f2a9c/data");
        assert_eq!(mount_of(&format!("{root_ro}{tmpfs}"), ram), None, "a tmpfs is no card");
        assert!(!read_only_now(&format!("{root_ro}{tmpfs}"), &[ram]), "the RAM folder is writable; the image under it is not the card");
        assert!(!read_only_now(root_ro, &[Path::new("/usr/share/pocket-ui-4f2a9c")]), "the system image is read-only by design");
        // The card itself, read-only: still said, with a tmpfs beside it.
        let card_ro = format!("{root_ro}{tmpfs}/dev/mmcblk0p2 /storage ext4 ro,noatime 0 0\n");
        assert!(read_only_now(&card_ro, &[Path::new("/storage/.config/pocket-ui-4f2a9c")]));
        // A tmpfs mounted into the card's tree: the folder is on it, not on the card under it.
        let ram_on_card = format!("{card_ro}tmpfs /storage/.config/pocket-ui-4f2a9c tmpfs rw 0 0\n");
        assert!(!read_only_now(&ram_on_card, &[Path::new("/storage/.config/pocket-ui-4f2a9c/saves")]));
        // A bind mount of the card: the longest mount point, the card's device and its read-only flag.
        let bind = format!("{root_ro}/dev/mmcblk0p2 /storage ext4 rw 0 0\n/dev/mmcblk0p2 /var/media/data-4f2a9c ext4 ro 0 0\n");
        assert_eq!(mount_of(&bind, Path::new("/var/media/data-4f2a9c/saves")), Some(("/dev/mmcblk0p2".into(), true)));
        assert_eq!(mount_of(&bind, Path::new("/storage/saves")), Some(("/dev/mmcblk0p2".into(), false)));
        assert_eq!(mount_of("/dev/mmcblk0p2 /storage ext4 ro 0 0\n", Path::new("/storage2-4f2a9c/x")), None, "a mount point is a whole folder");
        // Mount points with a space (and the other escapes `/proc/mounts` writes).
        let spaced = format!("{root_ro}/dev/sda1 /media/My\\040Card-4f2a9c ext4 ro 0 0\n");
        assert!(read_only_now(&spaced, &[Path::new("/media/My Card-4f2a9c/roms")]));
        assert_eq!(unescape("/a\\011b\\134c\\012d\\040e"), "/a\tb\\c\nd e");
        assert_eq!(unescape("/plain\\9x\\4"), "/plain\\9x\\4", "not an escape: kept as it is");
    }

    /// A data folder reached through a symlink is checked on the mount of the folder it points to.
    #[cfg(unix)]
    #[test]
    fn a_symlinked_folder_is_checked_where_it_really_is() {
        let dir = TestDir::new("cardhealth-link");
        let real = dir.join("real");
        std::fs::create_dir_all(real.join("data")).unwrap();
        let real = std::fs::canonicalize(&real).unwrap();
        let link = dir.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let point = real.to_string_lossy().replace(' ', "\\040");
        // The folder's own mount is a writable card; the one under it (by the link's path) a read-only one.
        let data = link.join("data");
        let mounts = format!("/dev/sdy1 / ext4 ro 0 0\n/dev/sdz1 {point} ext4 rw 0 0\n");
        assert!(!read_only_now(&mounts, &[data.as_path()]), "the link's folder is on the writable mount");
        let mounts_ro = format!("/dev/sdy1 / ext4 rw 0 0\n/dev/sdz1 {point} ext4 ro 0 0\n");
        assert!(read_only_now(&mounts_ro, &[data.as_path()]), "and its card going read-only is seen");
    }

    #[test]
    fn the_games_drive_is_an_exfat_partition_of_the_card_the_system_runs_from() {
        let stor = "/dev/mmcblk0p2 /storage ext4 rw,noatime 0 0\n";
        let on = |rest: &str| roms_on_games_drive(&format!("{stor}{rest}"));
        assert!(on("/dev/mmcblk0p3 /storage/games-external exfat rw 0 0\n/dev/mmcblk0p3 /storage/roms exfat rw 0 0\n"));
        assert!(!on(""), "no separate mount: games in STORAGE");
        assert!(!on("/dev/mmcblk0p2 /storage/roms ext4 rw 0 0\n"), "bound from STORAGE");
        assert!(!on("/dev/mmcblk1p1 /storage/roms exfat rw 0 0\n"), "a card in the second slot");
        assert!(!on("/dev/mmcblk0p3 /storage/roms ext4 rw 0 0\n"), "not the exFAT drive this card makes");
        assert!(!roms_on_games_drive(""), "nothing readable");
    }

    #[test]
    fn a_second_card_that_holds_a_system_image_is_spotted_by_the_label_of_its_roms() {
        let stor = "/dev/mmcblk0p2 /storage ext4 rw 0 0\n";
        let label = |dev: &str| match dev {
            "/dev/mmcblk0p2" | "/dev/mmcblk1p2" => Some("STORAGE".to_string()),
            "/dev/mmcblk1p1" => Some("GAMES".to_string()),
            _ => None,
        };
        let on = |rest: &str| roms_on_system_image(&format!("{stor}{rest}"), label);
        assert!(on("/dev/mmcblk1p2 /storage/games-external ext4 rw 0 0\n/dev/mmcblk1p2 /storage/roms ext4 rw 0 0\n"), "a flashed card's STORAGE");
        assert!(!on("/dev/mmcblk1p1 /storage/roms exfat rw 0 0\n"), "a games card");
        assert!(!on("/dev/mmcblk0p2 /storage/roms ext4 rw 0 0\n"), "bound from the running system's STORAGE");
        assert!(!on(""), "no separate mount");
        assert!(!on("/dev/mmcblk2p1 /storage/roms ext4 rw 0 0\n"), "no label");
        assert!(!roms_on_system_image("", label), "nothing readable");
    }

    #[test]
    fn the_card_is_the_longest_mount_the_path_lies_under() {
        assert_eq!(mount_of(MOUNTS, Path::new("/storage/roms")), Some(("/dev/mmcblk0p2".into(), false)));
        assert_eq!(mount_of(MOUNTS_RO, Path::new("/storage/roms")), Some(("/dev/mmcblk0p2".into(), true)));
        assert_eq!(mount_of("overlay / overlay rw 0 0\n", Path::new("/storage/roms")), None, "no device, nothing to say");
        // Merged Storage: the overlay on /storage/roms writes to the card's /storage under it, and that card is checked.
        let merged = "/dev/mmcblk0p2 /storage ext4 ro,noatime 0 0\noverlay /storage/roms overlay rw,lowerdir=/storage/games-internal 0 0\n";
        assert_eq!(mount_of(merged, Path::new("/storage/roms/snes")), Some(("/dev/mmcblk0p2".to_string(), true)));
        assert_eq!(mount_of("", Path::new("/storage")), None);
        assert_eq!(mount_of("/dev/sda1 /storage/roms ext4 rw 0 0\n/dev/mmcblk0p2 /storage ext4 rw 0 0\n", Path::new("/storage/roms/gba")).unwrap().0, "/dev/sda1");
    }

    #[test]
    fn the_log_is_read_for_the_cards_device_only() {
        let log = "[ 10.1] EXT4-fs (mmcblk0p2): mounted filesystem\n\
                   [ 99.2] EXT4-fs error (device mmcblk0p2): ext4_lookup:1855: inode #123: deleted inode referenced\n\
                   [ 99.3] EXT4-fs (mmcblk0p2): Remounting filesystem read-only\n\
                   [ 99.4] blk_update_request: I/O error, dev mmcblk0, sector 8 op 0x0:(READ)\n\
                   [ 99.5] EXT4-fs error (device sda1): other card\n";
        assert_eq!(log_signs(log, Some("mmcblk0p2")), LogSigns { ext4_error: true, remounted_read_only: true, io_error: true });
        let other = "EXT4-fs error (device sda1): somewhere else\n";
        assert!(!log_signs(other, Some("mmcblk0p2")).any(), "another disk's trouble is not this card's");
        assert!(log_signs(other, None).ext4_error);
        assert!(!log_signs("EXT4-fs (mmcblk0p2): mounted filesystem with ordered data mode\n", None).any());
        assert_eq!(disk_of("mmcblk0p2"), "mmcblk0");
        assert_eq!(disk_of("sda1"), "sda");
    }

    #[test]
    fn the_signs_add_up() {
        let clean = LogSigns::default();
        assert_eq!(judge(Facts { read_only: Some(false), error_count: Some(0), log: Some(clean) }), Health::Fine);
        assert_eq!(judge(Facts { read_only: Some(true), ..Default::default() }), Health::ReadOnly, "read-only wins");
        assert_eq!(judge(Facts { read_only: Some(false), error_count: Some(3), log: None }), Health::Errors, "the superblock remembers");
        assert_eq!(judge(Facts { read_only: Some(false), error_count: None, log: Some(LogSigns { io_error: true, ..clean }) }), Health::Errors);
        assert_eq!(judge(Facts::default()), Health::Unknown, "nothing could be read: said, not 'fine'");
        assert_eq!(judge(Facts { read_only: Some(false), ..Default::default() }), Health::Fine);
    }

    #[test]
    fn a_made_up_system_is_read_from_its_files() {
        let dir = TestDir::new("cardhealth");
        std::fs::create_dir_all(dir.join("proc")).unwrap();
        std::fs::create_dir_all(dir.join("sys/fs/ext4/mmcblk0p2")).unwrap();
        std::fs::write(dir.join("proc/mounts"), MOUNTS).unwrap();
        std::fs::write(dir.join("sys/fs/ext4/mmcblk0p2/errors_count"), "0\n").unwrap();
        let roms = Path::new("/storage/roms");
        assert_eq!(read_at(&dir, roms, Some("")), Health::Fine);
        std::fs::write(dir.join("sys/fs/ext4/mmcblk0p2/errors_count"), "12\n").unwrap();
        assert_eq!(read_at(&dir, roms, Some("")), Health::Errors);
        std::fs::write(dir.join("proc/mounts"), MOUNTS_RO).unwrap();
        assert_eq!(read_at(&dir, roms, None), Health::ReadOnly);
        assert_eq!(read_at(&dir.join("nothing"), roms, None), Health::Unknown, "no /proc at all");
    }
}
