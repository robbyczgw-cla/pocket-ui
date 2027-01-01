use super::*;
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use crate::signed_data::sha256_hex;
use crate::update_channel::{fetch_channel, parse_manifest, UpdateChannel};
use serde_json::json;

const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const GEN: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const POWER: &str = "sys/class/power_supply/axp2202-battery/capacity";
const USB: &str = "sys/class/power_supply/axp2202-usb/online";
const ACTIVE: &str = "sys/firmware/devicetree/base/chosen/baseos,native-boot";
const LOADER_FILE: &str = "etc/baseos/native-generation";
const BOOT: &str = "proc/sys/kernel/random/boot_id";
const OWNER: &str = "usr/share/baseos/pocket-cards.sh";
const NAME: &str = "pocket-ui-system-1.7.2.1-rg35xxsp.bosupd";
const ROOTFS: &[u8] = b"compressed rootfs";
const MOUNT: &str = "/dev/mmcblk0p6 /data ext4 rw,relatime 0 0";
const TF1: &str = "/dev/mmcblk0p7 /mnt/sdcard vfat rw 0 0";
const TF2: &str = "/dev/mmcblk1p1 /mnt/sdcard exfat rw 0 0";
const GPT: &str = "SLOT_ACTIVE=A\nSLOT_INACTIVE_START=1482752\nSLOT_SECTORS=1048576\n";

fn sign(data: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(SigningKey::from_bytes(&[39;32]).sign(data).to_bytes())
}

fn entry(tar: &mut Vec<u8>, name: &str, data: &[u8]) {
    let mut h = [0;512];
    h[..name.len()].copy_from_slice(name.as_bytes());
    h[124..135].copy_from_slice(format!("{:011o}", data.len()).as_bytes());
    h[156] = b'0';
    h[257..265].copy_from_slice(b"ustar\0\x30\x30");
    h[148..156].fill(b' ');
    let sum: usize = h.iter().map(|&b| b as usize).sum();
    h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    tar.extend(h);
    tar.extend(data);
    tar.resize(tar.len().next_multiple_of(512), 0);
}

fn package(target: &str, change: &str) -> Vec<u8> {
    let mut text = format!("format=baseos-update/1\ntarget={target}\nversion=1.7.2.1\nbuild=v1.7.2-pocket.1\nslot-sectors=1048576\nimage-size=536870912\nimage-sha256={SHA}\nnative-generation={GEN}\n");
    if let Some(key) = change.strip_prefix("field:") { text = text.replace(&format!("{key}="), &format!("{key}=0")); }
    if change == "duplicate" { text.push_str("target=rg35xxsp\n"); }
    let mut obj = json!({"kind":"pocket-ui-system/1","target":target,"version":"1.7.2.1","build":"v1.7.2-pocket.1",
        "min_app":"1.0.1","from":["1.6.0","1.7.2"],"image_sha256":SHA,"native_generation":GEN,
        "manifest_sha256":sha256_hex(text.as_bytes()),"rootfs_gz_sha256":sha256_hex(ROOTFS),"rootfs_gz_size":ROOTFS.len()});
    if change == "manifest" { obj["manifest_sha256"] = json!(SHA); }
    if change == "length" { obj["rootfs_gz_size"] = json!(ROOTFS.len() + 512); }
    if change == "kind" { obj["kind"] = json!("pocket-ui-system/2"); }
    if change == "manifest-size" { obj["manifest_size"] = json!(1); }
    let mut json = obj.to_string();
    let mut sig = sign(json.as_bytes());
    if change == "json" { json.push(' '); }
    if change == "unsigned" { sig = sign(b""); }
    let mut tar = vec![];
    entry(&mut tar, "manifest", text.as_bytes());
    entry(&mut tar, "pocket-ui-system.json", json.as_bytes());
    if change != "missing" { entry(&mut tar, "pocket-ui-system.sig", sig.as_bytes()); }
    entry(&mut tar, if change == "escape" { "../oot.img.gz" } else { "rootfs.img.gz" },
        if change == "rootfs" { b"Compressed rootfs" } else { ROOTFS });
    entry(&mut tar, "baseos-update", if change == "replaced" { b"Other" } else { b"other" });
    tar.extend([0;1024]);
    if change == "cut" { tar.truncate(tar.len()-512); }
    if change == "checksum" { tar[105] ^= 1; }
    tar
}

fn write(path: &Path, data: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

fn fixture_command(root: &Path, cmd: Command) -> Option<String> {
    let staged = root.join("mnt/sdcard").join(format!("0-{NAME}"));
    match cmd {
        Command::Geometry => fs::read_to_string(root.join("geometry")).ok(),
        Command::Status => {
            assert!(root.join(STATE).join("trial").is_file() && staged.is_file());
            if root.join("app-trial").exists() { write(&root.join("mnt/sdcard/pocket-ui/storage/pocket-ui/update-pending"), "trial"); }
            if root.join("os-trial").exists() { write(&root.join("data/update/state"), "trial"); }
            if root.join("drain").exists() { write(&root.join(POWER), "49"); }
            if root.join("swap").exists() { write(&staged, package("rg35xxsp","replaced")); }
            fs::read_to_string(root.join("status")).ok()
        }
        Command::Reboot => {
            if root.join("shutdown").exists() {
                write(&root.join("run/baseos-shutting-down"), "");
                return None;
            }
            if root.join("refuse").exists() { return None; }
            write(&root.join("rebooted"), "yes");
            Some(String::new())
        }
    }
}

fn release(version: &str, build: &str) -> String {
    format!("BASEOS_PLATFORM=h700\nBASEOS_TARGET=rg35xxsp\nBASEOS_VERSION={version}\nBASEOS_BUILD={build}\n")
}

struct Rig {
    host: Host,
    source: PathBuf,
    staged: PathBuf,
    _tmp: tempfile::TempDir,
}

impl Rig {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_owned();
        let card = root.join("mnt/sdcard");
        let host = Host { root, card: card.clone(), app: "1.0.1",
            key: SigningKey::from_bytes(&[39;32]).verifying_key().to_bytes(), run: fixture_command, flush: File::sync_all,
            free: |p| fs::read_to_string(p.join("free")).ok()?.parse().ok() };
        let source = host.root.join("storage/roms/pocket-ui/updates").join(NAME);
        let staged = card.join(format!("0-{NAME}"));
        let rig = Rig { host, source, staged, _tmp: tmp };
        rig.put("etc/baseos-release", release("1.6.0","v1.6.0"));
        rig.put(OWNER, "");
        rig.put(POWER,"50");
        rig.put(BOOT,"aa-11");
        rig.put(LOADER_FILE,[1;32]);
        rig.put(ACTIVE,[1;32]);
        rig.put("geometry",GPT);
        rig.put("proc/mounts",format!("{MOUNT}\n{TF1}"));
        rig.put("data/free",(24 << 20).to_string());
        rig.put("mnt/sdcard/free",(64 << 20).to_string());
        rig.put("status", format!("payload: {}\n         WILL APPLY on the next boot\n",rig.staged.display()));
        write(&rig.source,package("rg35xxsp",""));
        rig
    }
    fn put(&self, name: &str, data: impl AsRef<[u8]>) { write(&self.host.root.join(name),data); }
    fn look(&self) -> card::Look {
        card::with_system(&self.host, &[self.host.card.join("Roms/pocket-ui/updates"),self.source.parent().unwrap().into()], card::Look::Nothing)
    }
    fn offer(&self) -> Offer {
        match self.look() { card::Look::System(o) => o, other => panic!("{other:?}") }
    }
    fn install(&self) {
        self.host.install(&self.offer(), &self.data(), &Cancel::new(), &|_| {}).unwrap();
        assert_eq!(fs::read(&self.staged).unwrap(),fs::read(&self.source).unwrap());
        assert!(self.host.root.join("rebooted").is_file());
    }
    /// pocket-ui's data folder, in a boot that has not ended yet.
    fn data(&self) -> PathBuf {
        let data = self.host.root.join("app-data");
        if !data.exists() { crate::logs::begin_boot(&data, "boot-1", 1000); }
        data
    }
    /// What the next start says about how this boot ended.
    fn next_start_is_clean(&self) -> bool {
        crate::logs::begin_boot(&self.data(), "boot-2", 2000).is_none()
    }
    fn clean(&self) {
        assert!(!self.staged.exists() && !self.host.state("trial").exists());
    }
}

#[test]
fn signed_lists_choose_system_independently_and_keep_its_mirrors() {
    let rig = Rig::new();
    let host = &rig.host;
    let feed = |v: &str, target: &str| json!({"format":1,"target":"baseos-h700",
        "app":{"version":"1.0.1","url":"app","size":10,"sha256":SHA},
        "system":{"kind":"baseos-bosupd/1","version":v,"build":format!("v1.7.2-pocket.{}",v.split('.').next_back().unwrap()),
            "from":["1.6.0"],"min_app":"1.0.1","targets":{(target):{"url":"file","mirrors":["backup"],"size":111,
            "sha256":SHA,"image_sha256":SHA,"native_generation":GEN}}}}).to_string();
    let stable = "https://stable.invalid/update.json";
    let beta = "https://beta.invalid/update.json";
    let choose = |version: &str,target: &str| fetch_channel(UpdateChannel::Beta,stable,Some(beta),|url| {
        let text = if url == stable { feed("1.7.2.1","rg35xxsp") } else { feed(version,target) };
        let mut m = parse_manifest(text.as_bytes(),&sign(text.as_bytes()),&host.key)?;
        m.system = m.system.filter(|s| host.offer(s).is_some());
        Ok::<_,String>(m)
    }).unwrap();
    let (mut list,url) = choose("1.7.2.10","rg35xxsp");
    assert_eq!(url,stable);
    let offer = host.offer(list.system.as_ref().unwrap()).unwrap();
    assert_eq!(offer.version(),"1.7.2.10");
    assert_eq!(offer.release.download_urls(&url),["https://beta.invalid/file","https://beta.invalid/backup"]);
    assert_eq!(choose("1.7.2.2","rg40xxv").0.system.unwrap().version,"1.7.2.1");
    rig.put("proc/mounts",format!("{MOUNT}\n{TF2}"));
    assert!(host.offer(list.system.as_ref().unwrap()).is_none());
    let raw = feed("1.7.2.2","rg35xxsp");
    assert!(parse_manifest(raw.as_bytes(),&sign(b"other"),&host.key).is_err());
    let m: super::super::Manifest = serde_json::from_str(&raw).unwrap();
    assert!(host.offer(m.system.as_ref().unwrap()).is_none());
    assert!(network(list.system.as_ref().unwrap()).is_none());
    list.system.as_mut().unwrap().selected = Some("rg35xxsp".into());
    let state = crate::update_hint::State::default();
    assert_eq!(crate::update_hint::due(&list,"1.0.1",&state).as_deref(),Some("BaseOS 1.7.2.10"));
    assert_eq!(crate::update_hint::due(&list,"1.0.0",&state).as_deref(),Some("1.0.1"));
    let app = card::Look::Offer(card::Found { file: "app.zip".into(), manifest: list, id: "app".into() });
    let places = [rig.source.parent().unwrap().to_path_buf()];
    assert!(matches!(card::with_system(host,&places,app),card::Look::Offer(_)));
}

#[test]
fn visibility_requires_owned_h700_supported_version_confirmed_app_and_fresh_image() {
    let mut rig = Rig::new();
    let mut id = rig.offer().id;
    let allowed = |host: &Host,id: &Identity| host.eligible(id).is_ok();
    assert!(allowed(&rig.host,&id));
    rig.host.app = "1.0.0";
    assert!(!allowed(&rig.host,&id));
    rig.host.app = "1.0.1";
    for file in ["mnt/sdcard/pocket-ui/storage/pocket-ui/update-pending","data/pocket-ui-system/trial"] {
        rig.put(file,"1");
        assert!(!allowed(&rig.host,&id),"{file}");
        fs::remove_file(rig.host.root.join(file)).unwrap();
    }
    fs::remove_file(rig.host.root.join(OWNER)).unwrap();
    assert!(!allowed(&rig.host,&id));
    rig.put("data/pocket-seed/installed","");
    assert!(allowed(&rig.host,&id));
    rig.put("etc/baseos-release",release("1.6.0","v1.6.0").replace("h700","other"));
    assert!(!allowed(&rig.host,&id));
    for (v,b,ok) in [("1.7.2","v1.7.2",true),("1.5.0","other",false),("1.5.0.9","v1.5.0-pocket.9",true),
        ("1.5.0.9","foreign",false),("1.7.2.1","v1.7.2-pocket.1",false),("1.7.2.2","v1.7.2-pocket.2",false)] {
        rig.put("etc/baseos-release",release(v,b));
        assert_eq!(allowed(&rig.host,&id),ok,"{v} {b}");
    }
    rig.put("etc/baseos-release",release("1.6.0","v1.6.0"));
    id.target = "rg28xx".into();
    assert!(!allowed(&rig.host,&id));
    id.target = "rg35xxsp".into();
    rig.put("data/update/history",format!("{SHA} 1.7.2.1 v1.7.2-pocket.1\n"));
    assert!(!allowed(&rig.host,&id));
}

#[test]
fn every_signed_field_and_ustar_boundary_matters() {
    let rig = Rig::new();
    for change in ["checksum","field:format","field:target","field:version","field:build","field:slot-sectors","field:image-size",
        "field:image-sha256","field:native-generation","duplicate","json","unsigned","missing","escape","rootfs","manifest",
        "length","manifest-size","kind","cut"] {
        write(&rig.source,package("rg35xxsp",change));
        assert!(matches!(rig.look(),card::Look::Refused{..}),"{change}");
    }
}

#[test]
fn wrong_model_on_tf1_and_links_on_tf2_are_never_installable() {
    let rig = Rig::new();
    let tf1 = rig.host.card.join("Roms/pocket-ui/updates");
    let file = tf1.join(NAME.replace("rg35xxsp","rg40xxv"));
    write(&file,package("rg40xxv",""));
    fs::remove_file(&rig.source).unwrap();
    std::os::unix::fs::symlink(&file,&rig.source).unwrap();
    assert_eq!(rig.look().message(),"This file is for the RG40XX V.");
    fs::remove_file(file).unwrap();
    write(&tf1.join(NAME),package("rg35xxsp",""));
    assert_eq!(rig.offer().source,Some(tf1.join(NAME)));
    fs::rename(&tf1,rig.host.root.join("hidden")).unwrap();
    std::os::unix::fs::symlink(rig.host.root.join("hidden"),&tf1).unwrap();
    assert!(matches!(rig.look(),card::Look::Nothing));
}

#[test]
fn power_requires_measured_capacity_or_an_explicit_online_source() {
    let rig = Rig::new();
    assert_eq!(rig.host.power(),Ok(()));
    for (capacity,error) in [("49",LOW),("bad",UNKNOWN),("101",UNKNOWN)] {
        rig.put(POWER,capacity);
        assert_eq!(rig.host.power(),Err(error));
    }
    fs::remove_file(rig.host.root.join(POWER)).unwrap();
    for online in ["0","yes","2","1","0"] {
        rig.put(USB,online);
        assert_eq!(rig.host.power(),if online=="1" { Ok(()) } else { Err(UNKNOWN) });
    }
}

#[test]
fn only_a_single_tf1_mount_allows_offers_and_staging() {
    for mounts in [TF2.to_owned(), format!("{TF1}\n{TF2}"), format!("{TF2}\n{TF1}"),
                   format!("{TF1}\n{TF1}"), String::new()] {
        let rig = Rig::new();
        let offer = rig.offer();
        rig.put("proc/mounts", format!("{MOUNT}\n{mounts}"));
        assert!(matches!(rig.look(), card::Look::Nothing), "{mounts}");
        assert_eq!(rig.host.install(&offer, &rig.data(), &Cancel::new(), &|_| panic!("copy started")), Err(REFUSED.into()));
        rig.clean();
        assert!(!rig.host.card.join("pocket-ui").exists());
        assert_eq!(fs::read(&rig.source).unwrap(), package("rg35xxsp",""));
        assert!(!rig.host.root.join("rebooted").exists());
    }
}

#[test]
fn a_trial_on_tf1_cannot_withdraw_a_file_on_tf2() {
    let rig = Rig::new();
    rig.install();
    let note = fs::read(rig.host.state("trial")).unwrap();
    rig.put("proc/mounts", format!("{MOUNT}\n{TF2}"));
    write(&rig.staged, "other card");
    assert!(rig.host.conclude(true).unwrap().is_none());
    assert_eq!(fs::read(&rig.staged).unwrap(), b"other card");
    assert_eq!(fs::read(rig.host.state("trial")).unwrap(), note);
}

#[test]
fn failed_preconditions_leave_both_cards_untouched() {
    for (path,value,why) in [
        (POWER,"49",LOW),("geometry","",LAYOUT),("geometry",&GPT.replace("1048576","1"),LAYOUT),
        ("geometry",&GPT.replace("=A","=X"),LAYOUT),("geometry",&GPT.replace("1482752",""),LAYOUT),
        ("proc/mounts",&format!("{}\n{TF1}",MOUNT.replace("ext4","vfat")),DATA),
        ("proc/mounts",&format!("{}\n{TF1}",MOUNT.replace("rw","ro")),DATA),
        ("proc/mounts",&format!("{}\n{TF1}",MOUNT.replace("p6","p7")),DATA),("proc/mounts",TF1,DATA),
        ("data/free","25165823",DATA),("data/free","?",DATA),("mnt/sdcard/free","33554432",SPACE),
        ("mnt/sdcard/free","?",SPACE),("data/update/state","trial",TRIAL),
        ("mnt/sdcard/pocket-ui/storage/pocket-ui/update-pending","1",TRIAL),
        (ACTIVE,"short",LOADER),(LOADER_FILE,"short",LOADER),(ACTIVE,"22222222222222222222222222222222",LOADER),
    ] {
        let rig = Rig::new();
        let offer = rig.offer();
        rig.put(path,value);
        assert_eq!(rig.host.install(&offer, &rig.data(), &Cancel::new(),&|_|{}),Err(why.into()),"{path} {value}");
        rig.clean();
        assert!(!rig.host.storage().exists());
        assert_eq!(fs::read(&rig.source).unwrap(),package("rg35xxsp",""));
    }
}

#[test]
fn cancellation_changed_file_or_failed_restart_never_arms_the_card() {
    for change in ["cancel","replaced","cut","swap","drain","app-trial","os-trial","refuse","status","earlier","unrelated"] {
        let rig = Rig::new();
        let offer = rig.offer();
        match change {
            "cut" | "replaced" => write(&rig.source,package("rg35xxsp",change)),
            "earlier" => rig.put("status",format!("payload: other\n WILL APPLY on the next boot\npayload: {}\n WILL APPLY on the next boot\n",rig.staged.display())),
            "unrelated" => rig.put("status","payload: other\n WILL APPLY on the next boot\n"),
            _ => rig.put(change,""),
        }
        let cancel = Cancel::new();
        let result = rig.host.install(&offer, &rig.data(), &cancel,&|_| if change == "cancel" { cancel.cancel(); });
        assert!(result.is_err(),"{change}");
        if change == "cut" { assert!(!rig.host.part(&offer.release.sha256).exists()); }
        assert!(!rig.host.root.join("rebooted").exists(),"{change}");
        rig.clean();
        assert!(!rig.next_start_is_clean(),"{change}: the boot goes on, a power cut from now on is unexpected");
    }
}

/// The restart into the new system ends this boot on purpose, also when BaseOS stops the helper that asked for it.
#[test]
fn the_restart_after_a_system_update_is_no_unexpected_shutdown() {
    for change in ["", "shutdown"] {
        let rig = Rig::new();
        if !change.is_empty() { rig.put(change, ""); }
        assert_eq!(rig.host.install(&rig.offer(), &rig.data(), &Cancel::new(), &|_| {}), Ok(()));
        assert!(rig.next_start_is_clean(), "{change}");
        assert!(!rig.data().join("crash.log").exists(), "{change}: no restart code");
    }
}

#[test]
fn shutdown_keeps_the_payload_and_trial_if_the_reboot_helper_dies() {
    let rig = Rig::new();
    rig.put("shutdown", "");
    let result = rig.host.install(&rig.offer(), &rig.data(), &Cancel::new(), &|_| {});
    assert!(rig.host.root.join("run/baseos-shutting-down").exists());
    assert!(rig.staged.is_file() && rig.host.state("trial").is_file());
    assert_eq!(fs::read(&rig.staged).unwrap(), fs::read(&rig.source).unwrap());
    assert_eq!(result, Ok(()));
}

#[test]
fn successful_boot_disarms_the_trial_even_if_card_cleanup_fails() {
    let rig = Rig::new();
    rig.install();
    rig.put(BOOT, "bb-22");
    rig.put("etc/baseos-release", release("1.7.2.1","v1.7.2-pocket.1"));
    // A directory makes unlink fail even when the test runs as root.
    fs::remove_file(&rig.staged).unwrap();
    fs::create_dir(&rig.staged).unwrap();
    let result = rig.host.conclude(true);
    assert!(!rig.host.state("trial").exists());
    assert!(matches!(result, Ok(Some(Outcome::Message(s))) if s == "System updated to BaseOS 1.7.2."));
    assert!(rig.staged.is_dir());
    assert!(rig.host.conclude(true).unwrap().is_none());
}

#[test]
fn same_boot_disarms_before_restart_or_later_and_never_retries_by_itself() {
    let rig = Rig::new();
    assert!(rig.host.conclude(true).unwrap().is_none());
    rig.install();
    let note = fs::read_to_string(rig.host.state("trial")).unwrap();
    assert_eq!(field(&note,"starts"),Some("0"));
    assert_eq!(field(&note,"previous-generation").unwrap(),"01".repeat(32));
    let Some(Outcome::Restart(offer)) = rig.host.conclude(true).unwrap() else { panic!() };
    rig.clean();
    fs::remove_file(rig.host.root.join("rebooted")).unwrap();
    assert!(rig.host.conclude(true).unwrap().is_none());
    assert!(!rig.host.root.join("rebooted").exists());
    rig.host.install(&offer, &rig.data(), &Cancel::new(),&|_|{}).unwrap();
    assert!(rig.staged.exists());
}

#[test]
fn first_picture_reports_once_and_only_rollback_blocks_the_image_permanently() {
    for case in ["success","history","marker","failed","foreign"] {
        let rig = Rig::new();
        rig.install();
        rig.put(BOOT,"bb-22");
        match case {
            "success" => rig.put("etc/baseos-release",release("1.7.2.1","v1.7.2-pocket.1")),
            "history" => rig.put("data/update/history",format!("{SHA} 1.7.2.1 build\n")),
            "marker" => rig.put("data/pocket-ui-system/rolled-back","1"),
            "foreign" => rig.put("etc/baseos-release",release("1.6.0","different")),
            _ => {}
        }
        fs::remove_file(rig.host.root.join("rebooted")).unwrap();
        assert!(rig.host.conclude(false).unwrap().is_none());
        assert!(rig.staged.exists() && rig.host.state("trial").exists());
        let message = rig.host.conclude(true).unwrap();
        assert!(!rig.host.state("trial").exists());
        assert!(rig.host.conclude(true).unwrap().is_none());
        assert!(!rig.host.root.join("rebooted").exists());
        if case == "foreign" { assert!(message.is_none()); continue; }
        rig.clean();
        let Some(Outcome::Message(s)) = message else { panic!() };
        assert_eq!(s,match case { "success" => "System updated to BaseOS 1.7.2.", "failed" => FAILED, _ => BACK });
        rig.put("data/update/history","");
        assert_eq!(matches!(rig.look(),card::Look::System(_)),case=="failed","{case}");
    }
}

#[test]
fn signed_source_size_sha_identity_and_post_check_substitution() {
    for case in ["short","sha","id","rename","status-out","missing-power","history-error","bad-note","no-generation","card-full"] {
        let rig = Rig::new();
        let mut offer = rig.offer();
        match case {
            "short" => offer.release.size += 512,
            "sha" => offer.release.sha256 = GEN.into(),
            "id" => offer.id.native_generation = SHA.into(),
            "rename" => {
                fs::remove_file(&rig.source).unwrap();
                let alt = rig.host.root.join("outside");
                write(&alt,package("rg35xxsp",""));
                std::os::unix::fs::symlink(alt,&rig.source).unwrap();
            }
            "status-out" => { fs::remove_file(rig.host.root.join("status")).unwrap(); }
            "missing-power" => { fs::remove_file(rig.host.root.join(POWER)).unwrap(); }
            "history-error" => { fs::create_dir_all(rig.host.root.join("data/update/history")).unwrap(); }
            "bad-note" => rig.put(BOOT,""),
            "no-generation" => { fs::remove_file(rig.host.root.join(LOADER_FILE)).unwrap(); }
            "card-full" => rig.put("mnt/sdcard/free", (offer.size() + (32 << 20) - 1).to_string()),
            _ => unreachable!(),
        }
        assert!(rig.host.install(&offer, &rig.data(), &Cancel::new(),&|_|{}).is_err(),"{case}");
        if case == "short" { assert!(!rig.host.storage().exists(), "size mismatch must stop before copying"); }
        rig.clean();
        assert!(!rig.host.root.join("rebooted").exists());
    }
}

#[test]
fn the_actual_downloader_can_resume_and_cancel_without_publishing() {
    let rig = Rig::new();
    let mut offer = rig.offer();
    offer.source = None;
    offer.release.url = format!("file://{}",rig.source.display());
    let part = rig.host.part(&offer.release.sha256);
    let cancel = Cancel::new();
    let result = rig.host.install(&offer, &rig.data(), &cancel,&|n| if n > 0 { cancel.cancel(); });
    assert!(cancel.is_cancelled() && result.is_err(),"{result:?}");
    rig.clean();
    write(&part,&fs::read(&rig.source).unwrap()[..512]);
    rig.host.install(&offer, &rig.data(), &Cancel::new(),&|_|{}).unwrap();
    assert_eq!(fs::read(&rig.staged).unwrap(),fs::read(&rig.source).unwrap());
    assert!(!part.exists());
}

#[test]
fn wrong_model_message_covers_the_whole_family() {
    let rig = Rig::new();
    fs::remove_file(&rig.source).unwrap();
    for (target,name) in [("rg28xx","RG28XX"),("rg34xx","RG34XX"),("rg34xxsp","RG34XX SP"),("rg35xxh","RG35XX H"),
        ("rg35xxplus","RG35XX Plus / 2024"),("rg35xxpro","RG35XX Pro"),("rg35xxsp","RG35XX SP"),
        ("rg40xxh","RG40XX H"),("rg40xxv","RG40XX V"),("rgcubexx","RG CubeXX"),("rgsp","RG-SP")] {
        let here = if target == "rg35xxsp" { "rg28xx" } else { "rg35xxsp" };
        rig.put("etc/baseos-release",release("1.6.0","v1.6.0").replace("rg35xxsp",here));
        let path = rig.source.with_file_name(NAME.replace("rg35xxsp",target));
        write(&path,package(target,""));
        assert_eq!(rig.look().message(),format!("This file is for the {name}."));
        fs::remove_file(path).unwrap();
    }
}

#[test]
fn failed_write_only_retries_after_another_explicit_install() {
    let rig = Rig::new();
    rig.install();
    rig.put(BOOT,"22-bb");
    fs::remove_file(rig.host.root.join("rebooted")).unwrap();
    assert!(matches!(rig.host.conclude(true).unwrap(),Some(Outcome::Message(_))));
    assert!(matches!(rig.look(),card::Look::System(_)));
    assert!(rig.host.conclude(true).unwrap().is_none());
    rig.clean();
    assert!(!rig.host.root.join("rebooted").exists());
    rig.install();
}

#[test]
fn no_fast_loader_and_exact_space_threshold_are_allowed() {
    let rig = Rig::new();
    fs::remove_file(rig.host.root.join(ACTIVE)).unwrap();
    rig.put("mnt/sdcard/free",(rig.offer().size() + (32 << 20)).to_string());
    rig.install();
}

#[test]
fn other_hosts_never_accept_a_system_offer() {
    use card::Target::*;
    for (platform,android,allowed) in [(Baseos,false,true),(Baseos,true,false),(Rocknix,false,false),
        (Brick,false,false),(Darkos,false,false),(Rocknix,true,false)] {
        assert_eq!(Host::supported(platform,android),allowed);
    }
    assert!(Host::current().is_none());
}

#[test]
fn read_only_data_or_foreign_root_file_stops_before_copying() {
    use std::os::unix::fs::PermissionsExt;
    let rig = Rig::new();
    let offer = rig.offer();
    let data = rig.host.root.join("data");
    fs::set_permissions(&data,fs::Permissions::from_mode(0o555)).unwrap();
    let result = rig.host.install(&offer, &rig.data(), &Cancel::new(),&|_|{});
    fs::set_permissions(&data,fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(result,Err(DATA.into()));
    assert!(!rig.host.storage().exists());
    write(&rig.staged,b"other");
    assert_eq!(rig.host.install(&offer, &rig.data(), &Cancel::new(),&|_|{}),Err(REFUSED.into()));
    assert_eq!(fs::read(&rig.staged).unwrap(),b"other");
    assert!(!rig.host.storage().exists());
}

#[test]
fn malformed_note_cannot_remove_another_file() {
    let rig = Rig::new();
    rig.install();
    let path = rig.host.state("trial");
    let text = fs::read_to_string(&path).unwrap().replace(&format!("0-{NAME}"),"../../other");
    write(&path,text);
    rig.put("other","keep");
    rig.put(BOOT,"aa-22");
    assert!(rig.host.conclude(true).unwrap().is_none());
    assert_eq!(fs::read(rig.host.root.join("other")).unwrap(),b"keep");
    assert!(!path.exists());
}

#[test]
fn failed_file_directory_or_note_sync_never_reboots() {
    for case in ["file","directory","note","readback"] {
        let mut rig = Rig::new();
        let offer = rig.offer();
        let part = rig.host.part(&offer.release.sha256);
        match case {
            "file" => rig.host.flush = |f| if f.metadata()?.is_file() { Err(io::Error::other("writeback")) } else { f.sync_all() },
            "directory" => rig.host.flush = |f| if f.metadata()?.is_dir() { Err(io::Error::other("writeback")) } else { f.sync_all() },
            "note" => crate::fsutil::fail_next_write(),
            "readback" => {}
            _ => unreachable!(),
        }
        let result = rig.host.install(&offer, &rig.data(), &Cancel::new(),&|n| {
            if case == "readback" && n == offer.size() { write(&part,package("rg35xxsp","replaced")); }
        });
        assert!(result.is_err(),"{case}");
        rig.clean();
        assert!(!rig.host.root.join("rebooted").exists());
        if case == "readback" { assert!(!rig.host.root.join(STATE).exists()); }
    }
}

#[test]
fn symlink_in_place_of_the_package_is_never_an_offer() {
    let rig = Rig::new();
    let outside = rig.host.root.join("outside");
    fs::rename(&rig.source,&outside).unwrap();
    std::os::unix::fs::symlink(outside,&rig.source).unwrap();
    assert!(matches!(rig.look(),card::Look::Nothing));
}
