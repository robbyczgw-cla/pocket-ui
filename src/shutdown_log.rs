//! The shutdown path's own log (`<data dir>/logs/shutdown.log`, 2026-10-26: a "Power off" that rebooted left nothing
//! to read). Every power off and restart writes, and fsyncs line by line, what it did: which action and why, the
//! RTC alarm read back (`auto_off::Rtc::disarm_for_shutdown`), the command it runs and how that ended, plus the last
//! lines of pocket-ui's own log (still only in RAM, the logger copies it a second later) and of the kernel's.
//!
//! The file is one of the logger's streams (`logs::STREAMS`): it moves into `boot-<n>-…/` with the other logs when the
//! next boot starts, the newest [`logs::KEEP_BOOTS`] boots stay, and Report a problem sends the current one and the
//! previous boot's (`report.rs`). Size: [`CAP`] for a boot's file and its `.old`, 3 boots = 384 KB.

use std::fs::OpenOptions;
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{sync_channel, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::Mutex;
use std::time::Duration;

use crate::logs;

/// The most one boot's `shutdown.log` and its `.old` take together (three boots: 384 KB, far below 2 MB).
pub const CAP: u64 = 128 * 1024;
const _: () = assert!(3 * CAP < 2 * 1024 * 1024);
/// Lines of pocket-ui's log and of the kernel's kept with a power off.
const UI_LINES: usize = 40;
const KERNEL_LINES: usize = 25;

/// Where the data folder is (the same default as `main`).
pub fn default_dir() -> PathBuf {
    PathBuf::from(std::env::var("POCKETUI_DATA").unwrap_or_else(|_| "/storage/.config/pocket-ui".into()))
}

fn path(data_dir: &Path) -> PathBuf {
    data_dir.join(logs::DIR_NAME).join(logs::SHUTDOWN_LOG)
}

/// How long [`event`] and [`snapshot`] wait for the card. A healthy one takes milliseconds; past this it hangs, and the power
/// off goes on without the line.
const EVENT_LIMIT: Duration = Duration::from_secs(10);

/// One line, with the uptime and the clock, on the card before this returns. Failing to write costs the line, never
/// the power off.
pub fn event(data_dir: &Path, text: &str) {
    append(data_dir, format!("{} {text}\n", stamp()));
}

/// [`event`] for a caller that must go on whatever the card does (a deep sleep on its way down): waited for at most `limit`
/// (zero: only handed over). An error when the line isn't on the card by then; one that timed out may still get there.
pub fn event_within(data_dir: &Path, text: &str, limit: Duration) -> io::Result<()> {
    writer()?.write(data_dir, format!("{} {text}\n", stamp()), limit)
}

/// The one thread that writes the log: a card that hangs holds this thread and a few lines behind it, however often a sleep or a
/// power off is tried meanwhile.
struct Writer(SyncSender<Job>);

struct Job {
    dir: PathBuf,
    text: String,
    done: SyncSender<io::Result<()>>,
}

/// Lines that may wait behind a card that hangs; one more is refused.
const WAITING: usize = 32;

fn writer() -> io::Result<&'static Writer> {
    static ONE: Mutex<Option<&'static Writer>> = Mutex::new(None);
    let mut one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if one.is_none() {
        *one = Some(Box::leak(Box::new(Writer::start("shutdown-log")?)));
    }
    Ok(one.expect("set above"))
}

impl Writer {
    fn start(name: &str) -> io::Result<Writer> {
        let (tx, jobs) = sync_channel::<Job>(WAITING);
        std::thread::Builder::new().name(name.into()).spawn(move || {
            for job in jobs {
                let _ = job.done.try_send(put(&job.dir, &job.text));
            }
        })?;
        Ok(Writer(tx))
    }

    fn write(&self, dir: &Path, text: String, limit: Duration) -> io::Result<()> {
        let (done, wrote) = sync_channel(1);
        self.0.try_send(Job { dir: dir.to_path_buf(), text, done }).map_err(|e| match e {
            TrySendError::Full(_) => io::Error::new(io::ErrorKind::WouldBlock, "the card hangs and enough lines wait for it"),
            TrySendError::Disconnected(_) => io::Error::other("the log's writer ended"),
        })?;
        match wrote.recv_timeout(limit) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => Err(io::Error::new(io::ErrorKind::TimedOut, format!("not on the card within {limit:?}"))),
            Err(RecvTimeoutError::Disconnected) => Err(io::Error::other("the log's writer ended")),
        }
    }
}

fn stamp() -> String {
    let uptime = logs::read_uptime(Path::new("/proc/uptime"));
    format!("[{uptime:>9.3}] {}", crate::crash::timestamp(crate::recents::now_secs()))
}

fn append(data_dir: &Path, text: String) {
    if let Err(e) = writer().and_then(|w| w.write(data_dir, text, EVENT_LIMIT)) {
        // Not said when the card hangs: on some handhelds pocket-ui's own log is on the same card and would hang as well.
        if !matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) {
            eprintln!("shutdown log: a line was lost: {e}");
        }
    }
}

/// On the writer's thread only: two rolls of the file never overlap.
fn put(data_dir: &Path, text: &str) -> io::Result<()> {
    let file = path(data_dir);
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut log = logs::Rolling::new(file, CAP);
    // A single entry never takes more than a segment, so the cap holds however much is asked for.
    let max = (CAP / 2) as usize;
    if text.len() > max {
        let mut cut = max;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        log.try_append(&format!("{}\n", &text[..cut]))?;
    } else {
        log.try_append(text)?;
    }
    log.try_sync()
}

/// `event`, and the last lines of pocket-ui's log (`POCKETUI_LOG`) and of the kernel's ring buffer under it: what
/// was going on when the Pocket went down.
pub fn snapshot(data_dir: &Path, text: &str) {
    let ui_log = std::env::var_os("POCKETUI_LOG").map_or_else(|| PathBuf::from("/var/log/pocket-ui.log"), PathBuf::from);
    snapshot_from(data_dir, text, &ui_log, Path::new("/dev/kmsg"));
}

fn snapshot_from(data_dir: &Path, text: &str, ui_log: &Path, kmsg: &Path) {
    let mut out = format!("{} {text}\n", stamp());
    let ui = match (ui_log.parent(), ui_log.file_name().and_then(|n| n.to_str())) {
        (Some(dir), Some(name)) => logs::tail_lines(dir, name, UI_LINES),
        _ => Vec::new(),
    };
    out.push_str(&format!("  --- pocket-ui log, last {} lines ---\n", ui.len()));
    for l in &ui {
        out.push_str(&format!("  | {l}\n"));
    }
    let kernel = kernel_tail(kmsg, KERNEL_LINES);
    out.push_str(&format!("  --- kernel log, last {} lines ---\n", kernel.len()));
    for l in &kernel {
        out.push_str(&format!("  | {l}\n"));
    }
    append(data_dir, out);
}

/// The last `n` records of the kernel's ring buffer (`/dev/kmsg` read without waiting), formatted like dmesg.
fn kernel_tail(kmsg: &Path, n: usize) -> Vec<String> {
    let Ok(mut f) = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(kmsg) else { return Vec::new() };
    let mut lines: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    let mut buf = [0u8; 8192];
    for _ in 0..4096 {
        match f.read(&mut buf) {
            Ok(0) => break,
            Ok(len) => {
                for line in String::from_utf8_lossy(&buf[..len]).lines() {
                    if line.is_empty() || line.starts_with(' ') {
                        continue;
                    }
                    if let Some(m) = logs::parse_kmsg(line) {
                        lines.push_back(logs::format_kmsg(&m).trim_end().to_string());
                        if lines.len() > n {
                            lines.pop_front();
                        }
                    }
                }
            }
            // Records overwritten while reading: the next read goes on with the oldest left.
            Err(e) if e.raw_os_error() == Some(libc::EPIPE) => continue,
            Err(_) => break,
        }
    }
    lines.into()
}

/// How long the power command (`systemctl poweroff|reboot`) may take before it counts as failed. It returns at once
/// when systemd takes the job; one that hangs (logind behind a hung bus, RG556 29.11.2026) left the device in
/// "Switching off…" for good, with every later power request ignored. Past the limit the screen says it didn't work.
pub const POWER_COMMAND_LIMIT: std::time::Duration = std::time::Duration::from_secs(60);

/// How a command ended, for the log: "exit 0", "exit 1", "killed by signal 15", "not started: …", "no answer in 60s".
pub fn run_and_describe(cmd: &str) -> (bool, String) {
    run_and_describe_within(cmd, POWER_COMMAND_LIMIT)
}

/// `run_and_describe` with its own limit. Not `proc::status_with_timeout`: the tests' stand-in power commands
/// (`echo poweroff >> …`) must run under the mock, as they always did.
fn run_and_describe_within(cmd: &str, limit: std::time::Duration) -> (bool, String) {
    use std::os::unix::process::CommandExt;
    let child = std::process::Command::new("sh").arg("-c").arg(cmd).process_group(0).spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return (false, format!("not started: {e}")),
    };
    let end = std::time::Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if std::time::Instant::now() >= end => {
                // SAFETY: kill(2) with a negative pid signals only the group this child leads.
                unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
                let _ = child.kill();
                // Reaped beside, not here: a child stuck in the kernel (a hung bus) doesn't die at once, and the screen
                // must say the power command failed now.
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return (false, format!("no answer in {}s, stopped", limit.as_secs()));
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(20)),
            Err(e) => return (false, format!("not waited for: {e}")),
        }
    };
    match status.code() {
        Some(0) => (true, "exit 0".into()),
        Some(c) => (false, format!("exit {c}")),
        None => (false, format!("{status}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> crate::testutil::TestDir {
        crate::testutil::TestDir::new(&format!("shutdownlog-{name}"))
    }

    #[test]
    fn an_event_is_a_stamped_line_in_the_logs_folder() {
        let data = tmp("event");
        event(&data, "PowerOff asked");
        event(&data, "systemctl poweroff: exit 0");
        let text = std::fs::read_to_string(path(&data)).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].starts_with('[') && lines[0].ends_with("PowerOff asked") && lines[0].contains(" UTC "), "{text}");
        assert!(lines[1].ends_with("systemctl poweroff: exit 0"));
    }

    /// A pipe nobody reads in the log's place: opening it for writing blocks, as a write to a card that hangs does.
    fn hanging_card(data: &Path) -> PathBuf {
        use std::os::unix::ffi::OsStrExt;
        let file = path(data);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let name = std::ffi::CString::new(file.as_os_str().as_bytes()).unwrap();
        // SAFETY: a valid, terminated path.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        file
    }

    #[cfg(target_os = "linux")]
    fn threads_called(name: &str) -> usize {
        let tasks = std::fs::read_dir("/proc/self/task").unwrap().flatten();
        tasks.filter(|t| std::fs::read_to_string(t.path().join("comm")).is_ok_and(|c| c.trim() == name)).count()
    }

    #[test]
    fn a_card_that_does_not_answer_holds_a_bounded_event_only_that_long() {
        let data = tmp("stuck");
        let file = hanging_card(&data);
        let w = Writer::start("log-stuck").unwrap();
        let t = std::time::Instant::now();
        let ended = w.write(&data, "sleep: requested\n".into(), Duration::from_millis(100)).unwrap_err();
        assert!(ended.kind() == io::ErrorKind::TimedOut && t.elapsed() < Duration::from_secs(5), "{ended} {:?}", t.elapsed());
        // The card is back: the line that was given up gets there all the same, and the next ones do.
        assert!(std::fs::read_to_string(&file).unwrap().ends_with("sleep: requested\n"));
        std::fs::remove_file(&file).unwrap();
        w.write(&data, "sleep: saved ok\n".into(), crate::testutil::timeout(Duration::from_secs(5))).unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().ends_with("sleep: saved ok\n"));
    }

    /// The Pocket is put to sleep again and again while the card hangs: one thread and a bounded number of lines wait for it.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_card_that_hangs_for_long_costs_one_thread_and_a_few_lines() {
        let data = tmp("piled");
        let file = hanging_card(&data);
        let w = Writer::start("log-piled").unwrap();
        while threads_called("log-piled") == 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
        let ended: Vec<_> = (0..200).map(|i| w.write(&data, format!("line {i}\n"), Duration::ZERO).unwrap_err().kind()).collect();
        assert_eq!(threads_called("log-piled"), 1);
        // One in the writer's hands, the rest in the queue.
        let taken = ended.iter().filter(|k| **k == io::ErrorKind::TimedOut).count();
        assert!((WAITING..=WAITING + 1).contains(&taken), "{taken} lines wait");
        assert_eq!(ended.iter().filter(|k| **k == io::ErrorKind::WouldBlock).count(), 200 - taken, "{ended:?}");
        // The writer's thread comes free for the end of the test.
        drop(w);
        while threads_called("log-piled") > 0 {
            let _ = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(&file).and_then(|mut f| f.read(&mut [0u8; 4096]));
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_line_the_card_refuses_is_an_error_not_a_success() {
        let data = tmp("refused");
        // A file where the logs' folder belongs.
        std::fs::write(data.join(logs::DIR_NAME), "").unwrap();
        let ended = event_within(&data, "sleep: requested", crate::testutil::timeout(Duration::from_secs(5)));
        assert!(ended.is_err_and(|e| e.kind() != io::ErrorKind::TimedOut));
    }

    #[test]
    fn the_snapshot_keeps_the_last_lines_of_both_logs() {
        let data = tmp("snapshot");
        let ui = data.join("ram-pocket-ui.log");
        let lines: Vec<String> = (0..100).map(|i| format!("[{i}.000] ui line {i}")).collect();
        std::fs::write(&ui, lines.join("\n") + "\n").unwrap();
        let kmsg = data.join("kmsg");
        let records: Vec<String> = (0..60).map(|i| format!("6,{i},{}000000,-;kernel line {i}\n SUBSYSTEM=x", 5000 + i)).collect();
        std::fs::write(&kmsg, records.join("\n") + "\n").unwrap();
        snapshot_from(&data, "PowerOff: running systemctl poweroff", &ui, &kmsg);
        let text = std::fs::read_to_string(path(&data)).unwrap();
        assert!(text.contains("PowerOff: running systemctl poweroff"), "{text}");
        assert!(text.contains("| [99.000] ui line 99") && text.contains(&format!("| [{}.000] ui line {}", 100 - UI_LINES, 100 - UI_LINES)), "{text}");
        assert!(!text.contains("ui line 10\n"), "only the last lines");
        assert!(text.contains("kernel line 59") && text.contains(&format!("kernel line {}", 60 - KERNEL_LINES)), "{text}");
        assert!(!text.contains("kernel line 3\n") && !text.contains("SUBSYSTEM"), "{text}");
    }

    #[test]
    fn missing_sources_leave_a_snapshot_with_empty_sections_not_a_failure() {
        let data = tmp("nosources");
        snapshot_from(&data, "Reboot", &data.join("no-log"), &data.join("no-kmsg"));
        let text = std::fs::read_to_string(path(&data)).unwrap();
        assert!(text.contains("last 0 lines") && text.contains("Reboot"), "{text}");
    }

    #[test]
    fn the_file_and_its_old_segment_stay_under_the_cap() {
        let data = tmp("cap");
        for i in 0..3000 {
            event(&data, &format!("event {i} {}", "x".repeat(100)));
        }
        let size = |n: &str| std::fs::metadata(path(&data).with_file_name(n)).map_or(0, |m| m.len());
        let total = size(logs::SHUTDOWN_LOG) + size(&format!("{}.old", logs::SHUTDOWN_LOG));
        assert!(total <= CAP, "{total} bytes");
        assert!(total > CAP / 4, "it keeps a good stretch: {total}");
        let text = std::fs::read_to_string(path(&data)).unwrap();
        assert!(text.contains("event 2999"), "the newest is always there");
        // One huge entry never breaks the cap either.
        event(&data, &"y".repeat(1_000_000));
        let total = size(logs::SHUTDOWN_LOG) + size(&format!("{}.old", logs::SHUTDOWN_LOG));
        assert!(total <= CAP + 1, "{total} bytes");
    }

    #[test]
    fn three_boots_stay_and_the_total_is_far_below_two_megabytes() {
        let data = tmp("boots");
        for boot in 0..5u64 {
            logs::begin_boot(&data, &format!("boot-{boot}"), 1_791_900_000 + boot * 10_000);
            for i in 0..2000 {
                event(&data, &format!("boot {boot} event {i} {}", "z".repeat(80)));
            }
            snapshot_from(&data, &format!("boot {boot} last"), &data.join("none"), &data.join("none"));
        }
        let logs_dir = data.join(logs::DIR_NAME);
        let mut dirs: Vec<String> = std::fs::read_dir(&logs_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        dirs.sort();
        assert_eq!(dirs.len(), logs::KEEP_BOOTS - 1, "{dirs:?}: two archived boots and the current one");
        assert!(dirs[0].starts_with("boot-0003-") && dirs[1].starts_with("boot-0004-"), "{dirs:?}");
        // The newest archived boot kept its own shutdown log, with its last line.
        let last = std::fs::read_to_string(logs_dir.join(&dirs[1]).join(logs::SHUTDOWN_LOG)).unwrap();
        assert!(last.contains("boot 3 last"), "{last}");
        let mut total = 0;
        for e in walk(&logs_dir) {
            total += std::fs::metadata(&e).map_or(0, |m| m.len());
        }
        assert!(total <= 3 * CAP + 4096, "{total} bytes in all");
    }

    fn walk(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.path().is_dir() {
                out.extend(walk(&e.path()));
            } else {
                out.push(e.path());
            }
        }
        out
    }

    #[test]
    fn a_command_is_described_by_how_it_ended() {
        assert_eq!(run_and_describe("true"), (true, "exit 0".into()));
        // A power command that hangs is stopped and reported: never "Switching off…" for good.
        let t = std::time::Instant::now();
        assert_eq!(run_and_describe_within("sleep 20", std::time::Duration::from_millis(200)), (false, "no answer in 0s, stopped".into()));
        assert!(t.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(run_and_describe("exit 3"), (false, "exit 3".into()));
        let (ok, text) = run_and_describe("kill -9 $$");
        assert!(!ok && text.contains("signal"), "{text}");
    }
}
