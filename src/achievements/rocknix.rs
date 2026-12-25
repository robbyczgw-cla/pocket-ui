//! RetroAchievements in ROCKNIX's own emulators (PS2 in ARMSX2, GameCube and Wii in Dolphin, PSP in standalone PPSSPP
//! where it plays there (RK3326), and the games that play in RetroArch) with the account the player signed in with in
//! pocket-ui.
//!
//! ROCKNIX already carries an account to them: every start script (`start_armsx2.sh`, `start_dolphin_gc.sh`,
//! `start_dolphin_wii.sh`, `start_ppsspp.sh`) runs `cheevos_<emulator>.sh` first, which reads `global.retroachievements`
//! (the switch), `.username`, `.token` and `.hardcore` from system.cfg and writes them into the emulator's own files
//! (PCSX2.ini + secrets.ini, RetroAchievements.ini, ppsspp.ini + ppsspp_retroachievements.dat) at every start; with the
//! switch off ARMSX2's and PPSSPP's scripts turn achievements off there. EmulationStation sets those keys when someone
//! signs in there. pocket-ui does the same for its own sign-in before each game it doesn't play itself
//! ([`before_start`]), so the player signs in once. The token is the one the server gives at any login (`r=login2`).
//!
//! - **Softcore only**: the hardcore key is always written 0. In hardcore all three emulators refuse save-state loads,
//!   and pocket-ui's Continue is one (an unloaded Continue looks like lost progress). Per-system hardcore keys a player
//!   saved in EmulationStation (`n64.retroachievements.hardcore`) stay theirs.
//! - **RetroArch**: with the switch on, setsettings.sh turns RetroArch's achievements on too but passes only the user
//!   name and password (pocket-ui has no password). Without `cheevos_token` in retroarch.cfg RetroArch would try an empty
//!   password and show "RetroAchievements login failed" for two minutes, so the token goes there with the switch.
//! - **Someone else's sign-in stays**: when system.cfg already holds another user's account (EmulationStation), pocket-ui
//!   leaves every file alone ([`Plan::Theirs`]). A custom server (`.customhost`) is taken out with our token: it is a
//!   retroachievements.org token and goes nowhere else.
//! - **Signing out** ([`forget`]) takes back exactly what pocket-ui handed over, recognised by the tokens' SHA-256 kept
//!   in [`MARK`] (never a token itself; one line per token, written before the token goes anywhere): the switch off
//!   and the token out of system.cfg, and the token blanked wherever ROCKNIX's scripts copied it ([`COPIES`]: every
//!   emulator's file, retroarch.cfg, ROCKNIX's shutdown backup of system.cfg), whatever the format. Dolphin also gets
//!   `Enabled = False`: its script leaves the ini alone when the switch is off. A file that can't be read or written
//!   keeps the mark, and the next game start while signed out tries again; a sign-out only drops the hashes it read,
//!   so a sign-in meanwhile keeps its own.
//! - Another user's sign-in in EmulationStation: our token is taken back from the copies (RetroArch would otherwise
//!   pair their name with our token).
//! - ROCKNIX's scripts put the name and token into `sed` commands and ini lines as they are, so only plain ones are
//!   written ([`plain`]: RetroAchievements' user names and tokens are letters and digits).
//! - **Per emulator** ([`switch_for`]): the switch is turned on only for emulators whose script reads the token
//!   (ARMSX2, Dolphin, PPSSPP, RetroArch, AetherSX2, DuckStation, Flycast, SkyEmu, melonDS; DSperate on newer ROCKNIX
//!   passes `--cheevos` only with the switch on). start_gopher64.sh passes
//!   `--ra-password` unquoted from the password key, which pocket-ui never has: with the switch on, Gopher64 would take
//!   the game's path for the password and not start it, so a Gopher64 start turns the switch off first. Other starts
//!   leave it as it is.
//! - Only on ROCKNIX ([`Paths::device`]): not on the Brick, the dArkOS port or Android.
//! - The UI thread reads the files without ROCKNIX's lock and takes it only for a write, which happens once after
//!   signing in (and after another program changed the keys).

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::account::Account;
use crate::system_cfg::{self, SystemCfg};

/// ROCKNIX's switch for achievements in all of its emulators ("1": on).
pub const SWITCH: &str = "global.retroachievements";
pub const USERNAME: &str = "global.retroachievements.username";
pub const TOKEN: &str = "global.retroachievements.token";
pub const HARDCORE: &str = "global.retroachievements.hardcore";
/// A server other than retroachievements.org (cheevos_dolphin.sh's `HostUrl`).
pub const CUSTOM_HOST: &str = "global.retroachievements.customhost";
/// In pocket-ui's data folder: the SHA-256 of each token handed to ROCKNIX's files, one per line, while it may be there.
pub const MARK: &str = "retroachievements-rocknix.sha256";
/// Where ROCKNIX's scripts copy the token (ROCKNIX 20261001 `cheevos_*.sh`, `start_gopher64.sh`, `chksysconfig backup`).
pub const COPIES: &[&str] = &[
    "/storage/.config/system/configs/system.cfg.backup",
    "/storage/.config/dolphin-emu/RetroAchievements.ini",
    "/storage/.config/ARMSX2/inis/secrets.ini",
    "/storage/.config/aethersx2/inis/PCSX2.ini",
    "/storage/.config/ppsspp/PSP/SYSTEM/ppsspp_retroachievements.dat",
    "/storage/.config/flycast/emu.cfg",
    "/storage/.config/SkyEmu/ra_token.txt",
    "/storage/.config/duckstation/settings.ini",
    "/storage/.config/melonDS/melonDS.ini",
    "/storage/.config/gopher64/config.json",
];
/// How long a game start waits for ROCKNIX's lock (on the UI thread; only when the keys have to change).
const START_WAIT: Duration = Duration::from_secs(2);

/// The files this touches, so that tests can point them elsewhere.
#[derive(Clone, Debug)]
pub struct Paths {
    pub system_cfg: PathBuf,
    pub retroarch_cfg: PathBuf,
    /// The emulators' copies ([`COPIES`]).
    pub copies: Vec<PathBuf>,
    pub mark: PathBuf,
}

impl Paths {
    /// ROCKNIX's files, on ROCKNIX only (runemu.sh there, system.cfg there, not the dArkOS port, not Android's view).
    pub fn device(data_dir: &Path) -> Option<Paths> {
        let rocknix = Path::new("/usr/bin/runemu.sh").is_file()
            && Path::new(system_cfg::PATH).is_file()
            && !crate::device::darkos_port()
            && !crate::device::android_profile();
        rocknix.then(|| Paths {
            system_cfg: system_cfg::PATH.into(),
            retroarch_cfg: crate::ra_hotkeys::RETROARCH_CFG.into(),
            copies: COPIES.iter().map(PathBuf::from).collect(),
            mark: data_dir.join(MARK),
        })
    }
}

/// Whether `s` can go into ROCKNIX's scripts as it is: letters, digits and `_`, nothing that `sed` or an ini line
/// would read differently, and not `default` (which `set_setting` reads as "remove the key").
pub fn plain(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s != "default" && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The token's SHA-256 in hex: how [`MARK`] names it without keeping it.
pub fn mark_of(token: &str) -> String {
    Sha256::digest(token.trim().as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// What a game start does with ROCKNIX's switch.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Switch {
    /// The emulator's script reads the token: the account goes in, the switch on.
    On,
    /// The emulator's script would break with the switch on and no password (Gopher64): off for this start.
    Off,
    /// The game doesn't read ROCKNIX's keys (a port, hakuX, streaming): nothing changes.
    Leave,
}

/// [`Switch`] for the emulator a game starts in (the Runs on choice's name, as runemu.sh gets it in `--emulator=`).
pub fn switch_for(emulator: &str) -> Switch {
    let e = emulator.to_ascii_lowercase();
    if e.contains("gopher64") {
        return Switch::Off;
    }
    let readers = ["retroarch", "armsx2", "dolphin", "ppsspp", "aethersx2", "duckstation", "flycast", "skyemu", "melonds", "dsperate"];
    if readers.iter().any(|r| e.contains(r)) { Switch::On } else { Switch::Leave }
}

/// system.cfg with the switch off for one start, when it holds a token `marks` name (None: not ours, or off already).
pub fn switched_off(cfg: &str, marks: &[String]) -> Option<String> {
    let token = system_cfg::value(cfg, TOKEN).map(str::trim).filter(|t| !t.is_empty())?;
    let on = system_cfg::value(cfg, SWITCH).map(str::trim) != Some("0");
    (on && marks.contains(&mark_of(token))).then(|| system_cfg::with_setting(cfg, SWITCH, "0"))
}

/// What signing in asks of system.cfg.
#[derive(Debug, PartialEq, Eq)]
pub enum Plan {
    /// The file as it has to be.
    Write(String),
    /// It already holds the account as needed.
    AsIs,
    /// It holds another user's sign-in (EmulationStation): left alone.
    Theirs,
    /// The name or token isn't [`plain`].
    NotPlain,
}

/// system.cfg with the account in ROCKNIX's keys (switch on, softcore, no custom server).
pub fn plan(cfg: &str, account: &Account) -> Plan {
    if !plain(&account.username) || !plain(&account.token) {
        return Plan::NotPlain;
    }
    let get = |k| system_cfg::value(cfg, k).unwrap_or("");
    let (switch_on, token, user) = (get(SWITCH).trim() == "1", get(TOKEN).trim(), get(USERNAME).trim());
    if switch_on && !token.is_empty() && token != account.token && !user.eq_ignore_ascii_case(&account.username) {
        return Plan::Theirs;
    }
    let wanted = [(SWITCH, "1"), (USERNAME, account.username.as_str()), (TOKEN, account.token.as_str()), (HARDCORE, "0")];
    // A file saved with CRLF: Rust's lines() hides the \r, ROCKNIX's get_setting doesn't ("1\r" isn't "1").
    let stale = cfg.contains('\r')
        || wanted.iter().any(|(k, v)| system_cfg::value(cfg, k) != Some(*v))
        || !get(CUSTOM_HOST).trim().is_empty();
    if !stale {
        return Plan::AsIs;
    }
    let mut out = cfg.replace('\r', "");
    for (k, v) in wanted {
        out = system_cfg::with_setting(&out, k, v);
    }
    if system_cfg::value(&out, CUSTOM_HOST).is_some() {
        out = system_cfg::with_setting(&out, CUSTOM_HOST, "default");
    }
    Plan::Write(out)
}

/// system.cfg after signing out: the switch off and the token gone, when it holds a token `marks` name (None: it holds
/// another one or none, and stays as it is).
pub fn signed_out(cfg: &str, marks: &[String]) -> Option<String> {
    let token = system_cfg::value(cfg, TOKEN).map(str::trim).filter(|t| !t.is_empty())?;
    marks.contains(&mark_of(token)).then(|| system_cfg::with_setting(&system_cfg::with_setting(cfg, SWITCH, "0"), TOKEN, ""))
}

/// retroarch.cfg with the account's login and no custom server (None: as it is already).
pub fn retroarch_signed_in(cfg: &str, account: &Account) -> Option<String> {
    let value = |k: &str| crate::ra_hotkeys::value(cfg, k);
    if value("cheevos_username") == Some(account.username.as_str())
        && value("cheevos_token") == Some(account.token.as_str())
        && value("cheevos_custom_host").unwrap_or("").is_empty()
    {
        return None;
    }
    let mut lines = vec![("cheevos_username".to_string(), account.username.clone()), ("cheevos_token".to_string(), account.token.clone())];
    if value("cheevos_custom_host").is_some() {
        lines.push(("cheevos_custom_host".to_string(), String::new()));
    }
    Some(crate::ra_hotkeys::with_lines(cfg, &lines))
}

/// `text` with every token `marks` name blanked out, whatever the format (ini, cfg, JSON, a bare token file): each
/// run of letters, digits and `_` that hashes to a mark goes. None: none there.
pub fn blanked(text: &str, marks: &[String]) -> Option<String> {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut out = String::with_capacity(text.len());
    let (mut changed, mut rest) = (false, text);
    while !rest.is_empty() {
        let n = rest.find(|c: char| !word(c)).unwrap_or(rest.len());
        let (w, after) = rest.split_at(n);
        if (8..=64).contains(&w.len()) && marks.contains(&mark_of(w)) {
            changed = true;
        } else {
            out.push_str(w);
        }
        let m = after.find(word).unwrap_or(after.len());
        out.push_str(&after[..m]);
        rest = &after[m..];
    }
    changed.then_some(out)
}

/// Dolphin's ini after [`blanked`]: achievements off too (`cheevos_dolphin.sh` leaves the ini alone while the switch is
/// off, so Dolphin would keep trying with an empty token).
fn dolphin_off(ini: &str) -> String {
    ini.lines()
        .map(|l| if l.split_once('=').is_some_and(|(k, _)| k.trim() == "Enabled") { "Enabled = False" } else { l })
        .flat_map(|l| [l, "\n"])
        .collect()
}

/// Takes turns on the mark file: sign-outs and starts of this process read-modify-write it one at a time.
static MARKS: Mutex<()> = Mutex::new(());

/// The marks in the file (none when there is no file; an error when it can't be read).
fn read_marks(path: &Path) -> io::Result<Vec<String>> {
    match std::fs::read_to_string(path) {
        Ok(t) => Ok(t.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// `mark` in the file (kept with every other one).
fn add_mark(path: &Path, mark: &str) -> io::Result<()> {
    let _turn = MARKS.lock().unwrap_or_else(|e| e.into_inner());
    let mut marks = read_marks(path)?;
    if marks.iter().any(|m| m == mark) {
        return Ok(());
    }
    marks.push(mark.to_string());
    crate::fsutil::write_atomic(path, format!("{}\n", marks.join("\n")).as_bytes())
}

/// `gone` out of the file; the file goes when nothing is left. A mark added meanwhile stays.
fn drop_marks(path: &Path, gone: &[String]) -> io::Result<()> {
    let _turn = MARKS.lock().unwrap_or_else(|e| e.into_inner());
    let left: Vec<String> = read_marks(path)?.into_iter().filter(|m| !gone.contains(m)).collect();
    if left.is_empty() {
        return std::fs::remove_file(path).or_else(|e| if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) });
    }
    crate::fsutil::write_atomic(path, format!("{}\n", left.join("\n")).as_bytes())
}

/// What a write left out, in a log line.
fn note(what: &str, r: io::Result<()>) -> bool {
    if let Err(e) = &r {
        eprintln!("achievements: {what}: {e}");
    }
    r.is_ok()
}

/// Before a game that pocket-ui doesn't play itself: the account into ROCKNIX's keys and RetroArch's login. Signed out
/// (or another user signed in there): whatever pocket-ui handed over earlier is taken back now ([`forget`]).
pub fn before_start(p: &Paths, account: Option<&Account>, emulator: &str) {
    match switch_for(emulator) {
        Switch::Leave => return,
        Switch::Off => {
            if let Ok(marks) = read_marks(&p.mark) {
                let sys = SystemCfg { wait: START_WAIT, ..SystemCfg::at(&p.system_cfg) };
                if switched_off(&sys.read(), &marks).is_some() {
                    note("system.cfg", sys.edit(|cfg| switched_off(cfg, &marks)).map(|_| ()));
                }
            }
            return;
        }
        Switch::On => {}
    }
    let Some(account) = account else {
        if p.mark.exists() {
            forget(p);
        }
        return;
    };
    let sys = SystemCfg { wait: START_WAIT, ..SystemCfg::at(&p.system_cfg) };
    let mut next = plan(&sys.read(), account);
    if next == Plan::Theirs && p.mark.exists() {
        // A direct account change can leave our previous login here. Retract only marked tokens,
        // then read the file again before deciding whether another user's login owns it.
        forget(p);
        next = plan(&sys.read(), account);
    }
    let wanted = match next {
        Plan::Theirs => {
            println!("achievements: ROCKNIX's emulators keep the RetroAchievements account set up there");
            return;
        }
        Plan::NotPlain => {
            println!("achievements: this account's name can't go into ROCKNIX's emulators");
            return;
        }
        Plan::AsIs => false,
        Plan::Write(_) => true,
    };
    // Marked before the token goes anywhere, so a sign-out finds every copy there is.
    if !note("the RetroAchievements mark", add_mark(&p.mark, &mark_of(&account.token))) {
        return;
    }
    if wanted {
        // Again under the lock, from the file as it is then.
        let wrote = sys.edit(|cfg| match plan(cfg, account) {
            Plan::Write(out) => Some(out),
            _ => None,
        });
        if !note("system.cfg", wrote.map(|_| ())) || plan(&sys.read(), account) != Plan::AsIs {
            return;
        }
    }
    if let Ok(cfg) = std::fs::read_to_string(&p.retroarch_cfg) {
        if let Some(out) = retroarch_signed_in(&cfg, account) {
            note("retroarch.cfg", crate::fsutil::write_atomic(&p.retroarch_cfg, out.as_bytes()));
        }
    }
}

/// Signing out: every copy of the tokens pocket-ui handed over is taken back ([`MARK`] says which). Returns whether all
/// of it went (then those marks go too).
pub fn forget(p: &Paths) -> bool {
    let marks = match read_marks(&p.mark) {
        Ok(m) if m.is_empty() => return true,
        Ok(m) => m,
        Err(e) => return note("the RetroAchievements mark", Err(e)),
    };
    let mut ok = true;
    let sys = SystemCfg::at(&p.system_cfg);
    match std::fs::read_to_string(&p.system_cfg) {
        Ok(cfg) if signed_out(&cfg, &marks).is_some() => ok &= note("system.cfg", sys.edit(|cfg| signed_out(cfg, &marks)).map(|_| ())),
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => ok &= note("system.cfg", Err(e)),
    }
    for path in std::iter::once(&p.retroarch_cfg).chain(&p.copies) {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => {
                ok &= note(&path.display().to_string(), Err(e));
                continue;
            }
        };
        if let Some(mut out) = blanked(&text, &marks) {
            if path.file_name().is_some_and(|n| n == "RetroAchievements.ini") {
                out = dolphin_off(&out);
            }
            ok &= note(&path.display().to_string(), crate::fsutil::write_atomic(path, out.as_bytes()));
        }
    }
    ok && note("the RetroAchievements mark", drop_marks(&p.mark, &marks))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(name: &str, token: &str) -> Account {
        Account { username: name.into(), token: token.into(), ..Default::default() }
    }

    /// ROCKNIX's own start values (usr/config/system/configs/system.cfg, 20261001), trimmed.
    const ROCKNIX: &str = "system.hostname=ROCKNIX\nglobal.retroachievements=0\nglobal.retroachievements.hardcore=0\nglobal.retroachievements.password=\nglobal.retroachievements.username=\nwifi.enabled=1\n";
    const TOK: &str = "AbC123tokXyZ";
    const OTHER: &str = "Zz9otherTok77";

    fn get<'a>(cfg: &'a str, key: &str) -> Option<&'a str> {
        system_cfg::value(cfg, key)
    }

    fn written(cfg: &str, a: &Account) -> String {
        match plan(cfg, a) {
            Plan::Write(out) => out,
            other => panic!("expected a write, got {other:?}"),
        }
    }

    fn marks(tokens: &[&str]) -> Vec<String> {
        tokens.iter().map(|t| mark_of(t)).collect()
    }

    #[test]
    fn signing_in_turns_rocknix_emulators_on_in_softcore() {
        let cfg = written(ROCKNIX, &account("Alex", TOK));
        assert_eq!(get(&cfg, SWITCH), Some("1"), "cheevos_*.sh stop early unless the switch is 1");
        assert_eq!(get(&cfg, USERNAME), Some("Alex"));
        assert_eq!(get(&cfg, TOKEN), Some(TOK), "cheevos_*.sh need the token");
        assert_eq!(get(&cfg, HARDCORE), Some("0"));
        assert_eq!(cfg.matches("global.retroachievements=").count(), 1, "one line per key, as set_setting leaves it");
        assert!(cfg.contains("system.hostname=ROCKNIX\n") && cfg.contains("wifi.enabled=1\n"), "other keys stay");
        assert_eq!(plan(&cfg, &account("Alex", TOK)), Plan::AsIs, "the next start finds it done");
    }

    #[test]
    fn hardcore_of_the_same_user_is_turned_off() {
        // Hardcore refuses save-state loads in ARMSX2, Dolphin and PPSSPP: Continue would not load.
        let es = written(ROCKNIX, &account("Alex", TOK)).replace("hardcore=0", "hardcore=1");
        assert_eq!(get(&written(&es, &account("alex", TOK)), HARDCORE), Some("0"));
    }

    #[test]
    fn another_users_emulationstation_sign_in_is_left_alone() {
        let theirs = written(ROCKNIX, &account("Other", OTHER));
        assert_eq!(plan(&theirs, &account("Alex", TOK)), Plan::Theirs);
        // Switched off there: theirs no longer counts, ours goes in.
        let off = theirs.replace("global.retroachievements=1", "global.retroachievements=0");
        assert!(matches!(plan(&off, &account("Alex", TOK)), Plan::Write(_)));
    }

    #[test]
    fn a_custom_server_never_gets_our_token() {
        let cfg = format!("{ROCKNIX}global.retroachievements.customhost=http://test.example\n");
        assert_eq!(get(&written(&cfg, &account("Alex", TOK)), CUSTOM_HOST), None);
        let ra = retroarch_signed_in("cheevos_custom_host = \"http://test.example\"\n", &account("Alex", TOK)).unwrap();
        assert!(ra.contains("cheevos_custom_host = \"\"") && ra.contains(&format!("cheevos_token = \"{TOK}\"")), "{ra}");
    }

    #[test]
    fn a_crlf_file_is_rewritten_for_rocknix_shell_reads() {
        let done = written(ROCKNIX, &account("Alex", TOK)).replace('\n', "\r\n");
        let out = written(&done, &account("Alex", TOK));
        assert!(!out.contains('\r'));
        assert_eq!(get(&out, SWITCH), Some("1"));
    }

    #[test]
    fn names_or_tokens_sed_would_misread_are_not_written() {
        for (n, t) in [("Rob/ert", "tok"), ("Alex", "a&b"), ("Alex", "a\nb"), ("", "tok"), ("Alex", ""), ("Alex", "default")] {
            assert_eq!(plan(ROCKNIX, &account(n, t)), Plan::NotPlain, "{n:?} {t:?}");
        }
    }

    #[test]
    fn signing_out_clears_only_the_token_we_handed_over() {
        let ours = written(ROCKNIX, &account("Alex", TOK));
        let out = signed_out(&ours, &marks(&[TOK])).unwrap();
        assert_eq!((get(&out, SWITCH), get(&out, TOKEN)), (Some("0"), Some("")));
        let theirs = written(ROCKNIX, &account("Other", OTHER));
        assert!(signed_out(&theirs, &marks(&[TOK])).is_none());
        assert!(signed_out(ROCKNIX, &marks(&[TOK])).is_none(), "never signed in there: nothing to clear");
    }

    #[test]
    fn every_copy_format_is_blanked_and_only_ours() {
        let m = marks(&[TOK]);
        for (before, after) in [
            (format!("[Achievements]\nToken = {TOK}\nToken = {TOK}\nToken =\n"), "[Achievements]\nToken = \nToken = \nToken =\n".to_string()),
            (format!("cheevos_token = \"{TOK}\"\nvideo = \"gl\"\n"), "cheevos_token = \"\"\nvideo = \"gl\"\n".to_string()),
            (format!("{{\"retroachievements\":{{\"token\":\"{TOK}\",\"user\":\"Alex\"}}}}"), "{\"retroachievements\":{\"token\":\"\",\"user\":\"Alex\"}}".to_string()),
            (format!("{TOK}\n"), "\n".to_string()),
            (format!("RA_Token={TOK}\nRA_Username=Alex\n"), "RA_Token=\nRA_Username=Alex\n".to_string()),
        ] {
            assert_eq!(blanked(&before, &m).as_deref(), Some(after.as_str()), "{before}");
        }
        assert!(blanked(&format!("Token = {OTHER}\nUsername = Alex\n"), &m).is_none(), "another token stays");
        // Dolphin's own script leaves the ini alone with the switch off: achievements go off with the token.
        let ini = blanked(&format!("[Achievements]\nEnabled = True\nHardcoreEnabled = False\nApiToken = {TOK}\n"), &m).unwrap();
        assert_eq!(dolphin_off(&ini), "[Achievements]\nEnabled = False\nHardcoreEnabled = False\nApiToken = \n");
    }

    #[test]
    fn a_sign_out_drops_only_the_marks_it_read() {
        let dir = crate::testutil::TestDir::new("ra-rocknix-marks");
        let f = dir.join(MARK);
        add_mark(&f, &mark_of(TOK)).unwrap();
        add_mark(&f, &mark_of(TOK)).unwrap();
        add_mark(&f, &mark_of(OTHER)).unwrap();
        assert_eq!(read_marks(&f).unwrap(), marks(&[TOK, OTHER]), "kept once each, in order");
        drop_marks(&f, &marks(&[TOK])).unwrap();
        assert_eq!(read_marks(&f).unwrap(), marks(&[OTHER]), "a sign-in made meanwhile keeps its mark");
        drop_marks(&f, &marks(&[OTHER])).unwrap();
        assert!(!f.exists());
    }

    /// The files in a scratch folder of their own (removed when the returned `TestDir` drops, also on a panic).
    fn temp_paths(tag: &str) -> (crate::testutil::TestDir, Paths) {
        let dir = crate::testutil::TestDir::new(&format!("ra-rocknix-{tag}"));
        let p = Paths {
            system_cfg: dir.join("system.cfg"),
            retroarch_cfg: dir.join("retroarch.cfg"),
            copies: vec![dir.join("RetroAchievements.ini"), dir.join("secrets.ini"), dir.join("ppsspp_retroachievements.dat"), dir.join("system.cfg.backup")],
            mark: dir.join(MARK),
        };
        (dir, p)
    }

    fn has_token(p: &Paths, token: &str) -> Vec<String> {
        std::iter::once(&p.system_cfg)
            .chain(std::iter::once(&p.retroarch_cfg))
            .chain(&p.copies)
            .filter(|f| std::fs::read_to_string(f).is_ok_and(|t| t.contains(token)))
            .map(|f| f.display().to_string())
            .collect()
    }

    /// What ROCKNIX's scripts and its shutdown write from system.cfg at the next starts.
    fn rocknix_copies(p: &Paths, token: &str) {
        std::fs::write(&p.copies[0], format!("[Achievements]\nEnabled = True\nApiToken = {token}\n")).unwrap();
        std::fs::write(&p.copies[1], format!("[Achievements]\nToken = {token}\nToken =\n")).unwrap();
        std::fs::write(&p.copies[2], format!("{token}\n")).unwrap();
        std::fs::copy(&p.system_cfg, &p.copies[3]).unwrap();
    }

    #[test]
    fn a_start_hands_over_and_a_sign_out_takes_every_copy_back() {
        let (dir, p) = temp_paths("cycle");
        std::fs::write(&p.system_cfg, ROCKNIX).unwrap();
        std::fs::write(&p.retroarch_cfg, "video_driver = \"gl\"\n").unwrap();
        before_start(&p, Some(&account("Alex", TOK)), "armsx2");
        let cfg = std::fs::read_to_string(&p.system_cfg).unwrap();
        assert_eq!((get(&cfg, SWITCH), get(&cfg, HARDCORE)), (Some("1"), Some("0")));
        let ra = std::fs::read_to_string(&p.retroarch_cfg).unwrap();
        assert!(ra.contains(&format!("cheevos_token = \"{TOK}\"")), "RetroArch never tries an empty password: {ra}");
        assert!(!std::fs::read_to_string(&p.mark).unwrap().contains(TOK), "the mark is a hash, not the token");
        rocknix_copies(&p, TOK);
        assert!(forget(&p));
        assert!(has_token(&p, TOK).is_empty(), "still there: {:?}", has_token(&p, TOK));
        assert_eq!(get(&std::fs::read_to_string(&p.system_cfg).unwrap(), SWITCH), Some("0"));
        assert!(std::fs::read_to_string(&p.copies[0]).unwrap().contains("Enabled = False"), "Dolphin is off too");
        assert!(!p.mark.exists(), "all taken back: the mark goes");
        assert!(!dir.join("system.cfg.lock").exists(), "the lock is given back");
    }

    #[test]
    fn a_copy_that_cant_be_read_keeps_the_mark_and_is_taken_back_later() {
        let (_dir, p) = temp_paths("retry");
        std::fs::write(&p.system_cfg, ROCKNIX).unwrap();
        before_start(&p, Some(&account("Alex", TOK)), "armsx2");
        rocknix_copies(&p, TOK);
        // Dolphin's ini can't be read at the sign-out (a directory in its place stands for a card error).
        let ini = std::fs::read(&p.copies[0]).unwrap();
        std::fs::remove_file(&p.copies[0]).unwrap();
        std::fs::create_dir(&p.copies[0]).unwrap();
        assert!(!forget(&p), "not all taken back");
        assert!(p.mark.exists(), "the mark stays for the next try");
        // Meanwhile someone else signs in and plays: the earlier mark stays beside theirs.
        before_start(&p, Some(&account("Other", OTHER)), "dolphin");
        assert_eq!(read_marks(&p.mark).unwrap(), marks(&[TOK, OTHER]));
        std::fs::remove_dir(&p.copies[0]).unwrap();
        std::fs::write(&p.copies[0], ini).unwrap();
        // They sign out too, the account file goes; the next start finishes both.
        before_start(&p, None, "retroarch");
        assert!(has_token(&p, TOK).is_empty() && has_token(&p, OTHER).is_empty(), "{:?} {:?}", has_token(&p, TOK), has_token(&p, OTHER));
        assert!(!p.mark.exists());
    }

    #[test]
    fn direct_account_switch_uses_the_new_login_on_the_first_external_start() {
        let (_dir, p) = temp_paths("switch");
        std::fs::write(&p.retroarch_cfg, "video_fullscreen = true\n").unwrap();
        std::fs::write(&p.system_cfg, ROCKNIX).unwrap();
        before_start(&p, Some(&account("First", TOK)), "dolphin");
        rocknix_copies(&p, TOK);
        let foreign = "unrelated=keep_me\n";
        std::fs::write(&p.copies[1], foreign).unwrap();
        before_start(&p, Some(&account("Second", OTHER)), "retroarch");
        let cfg = std::fs::read_to_string(&p.system_cfg).unwrap();
        assert_eq!(get(&cfg, SWITCH), Some("1"));
        assert_eq!(get(&cfg, USERNAME), Some("Second"));
        assert!(get(&cfg, TOKEN) == Some(OTHER));
        assert!(std::fs::read_to_string(&p.retroarch_cfg).unwrap().contains(OTHER));
        assert!(has_token(&p, TOK).is_empty());
        assert_eq!(std::fs::read_to_string(&p.copies[1]).unwrap(), foreign);
    }

    #[test]
    fn another_users_setup_is_not_touched_but_our_old_copies_go() {
        let (_dir, p) = temp_paths("theirs");
        let theirs = written(ROCKNIX, &account("Other", OTHER));
        std::fs::write(&p.system_cfg, &theirs).unwrap();
        std::fs::write(&p.retroarch_cfg, format!("cheevos_token = \"{OTHER}\"\n")).unwrap();
        before_start(&p, Some(&account("Alex", TOK)), "armsx2");
        assert_eq!(std::fs::read_to_string(&p.system_cfg).unwrap(), theirs);
        assert_eq!(std::fs::read_to_string(&p.retroarch_cfg).unwrap(), format!("cheevos_token = \"{OTHER}\"\n"));
        assert!(!p.mark.exists(), "nothing handed over");
        // Our token from before they signed in there: RetroArch would pair their name with it.
        add_mark(&p.mark, &mark_of(TOK)).unwrap();
        std::fs::write(&p.retroarch_cfg, format!("cheevos_token = \"{TOK}\"\n")).unwrap();
        before_start(&p, Some(&account("Alex", TOK)), "armsx2");
        assert!(has_token(&p, TOK).is_empty());
        assert_eq!(std::fs::read_to_string(&p.system_cfg).unwrap(), theirs);
    }

    #[test]
    fn a_gopher64_start_turns_the_switch_off_and_the_next_ps2_start_on_again() {
        // start_gopher64.sh: `--ra-password $ra_password` unquoted; empty, Gopher64 takes the game's path for it.
        assert_eq!((switch_for("gopher64"), switch_for("armsx2"), switch_for("RetroArch"), switch_for("hakux")), (Switch::Off, Switch::On, Switch::On, Switch::Leave));
        assert_eq!(switch_for("dsperate"), Switch::On, "start_dsperate.sh passes --cheevos only with the switch on");
        let (_dir, p) = temp_paths("gopher");
        std::fs::write(&p.system_cfg, ROCKNIX).unwrap();
        before_start(&p, Some(&account("Alex", TOK)), "armsx2");
        before_start(&p, Some(&account("Alex", TOK)), "gopher64");
        let cfg = std::fs::read_to_string(&p.system_cfg).unwrap();
        assert_eq!(get(&cfg, SWITCH), Some("0"), "Gopher64 starts without --ra-username/--ra-password");
        before_start(&p, Some(&account("Alex", TOK)), "hakux");
        assert_eq!(get(&std::fs::read_to_string(&p.system_cfg).unwrap(), SWITCH), Some("0"), "a game that doesn't read the keys changes nothing");
        before_start(&p, Some(&account("Alex", TOK)), "dolphin");
        assert_eq!(get(&std::fs::read_to_string(&p.system_cfg).unwrap(), SWITCH), Some("1"));
        // Someone else's sign-in: their switch stays on even for Gopher64 (their password is there).
        let theirs = written(ROCKNIX, &account("Other", OTHER));
        std::fs::write(&p.system_cfg, &theirs).unwrap();
        before_start(&p, Some(&account("Alex", TOK)), "gopher64");
        assert_eq!(std::fs::read_to_string(&p.system_cfg).unwrap(), theirs);
    }

    /// Copies of a device's files that come to this machine keep no sign-in (scripts/ra-redact.py: every format above
    /// and pocket-ui's own retroachievements.json), and the tools that fetch from a device run it.
    #[test]
    fn device_copies_on_this_machine_are_blanked() {
        let out = std::process::Command::new("python3")
            .args(["-I", "scripts/ra-redact.py", "selftest"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .expect("run scripts/ra-redact.py");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        // Read at run time: the public source tree leaves some device tools out. A tool may be missing only there
        // (no scripts/public-exclude.txt); in the full repository every one must exist and run the redaction.
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let full_repo = root.join("scripts/public-exclude.txt").exists();
        for tool in ["scripts/rocknix-compare.sh", "scripts/device-check.sh", "scripts/latency.sh"] {
            let text = match std::fs::read_to_string(root.join(tool)) {
                Ok(text) => text,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && !full_repo => continue,
                Err(e) => panic!("{tool}: {e}"),
            };
            assert!(text.contains("ra-redact.py"), "{tool} brings device files here without scripts/ra-redact.py");
        }
    }
}
