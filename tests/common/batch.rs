//! Many snapshots from few pocket-ui starts: `--snapshot-batch /dev/stdin` takes one job at a time and paints each in a
//! copy of itself as it was right after the start, on the data folder as the start left it; what it recorded of a job is
//! on disk once it says `batch-done`. The start (library, fonts, compositor) is paid once for every environment the jobs
//! share, not once a picture. A test paints a job by its own process when it has a finding (for its picture), and every
//! job with `POCKETUI_BATCH_CHECK=1`, which fails it when the two differ.

#![allow(dead_code)]

use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a batch may take to leave once no more jobs come; `BATCH_END_MS` in its command's environment sets another.
const END: Duration = Duration::from_secs(60);

/// One job: the columns of `--snapshot-batch`. What is left out is not recorded.
pub struct Line<'a> {
    pub state: &'a str,
    /// "WxH"; empty: the device's screen, as a snapshot without `POCKETUI_SNAPSHOT_SIZE`.
    pub resolution: &'a str,
    pub lang: &'a str,
    pub font: &'a str,
    /// "off", "on" or a palette, as `POCKETUI_RETRO`.
    pub retro: &'a str,
    pub letters: &'a str,
    pub text_size: &'a str,
    pub png: &'a Path,
    pub visible: Option<&'a Path>,
    pub boxes: Option<&'a Path>,
    pub metas: Option<&'a Path>,
    pub titles: Option<&'a Path>,
    pub probe: Option<&'a Path>,
}

impl Default for Line<'_> {
    fn default() -> Self {
        let png = Path::new("");
        Line { state: "", resolution: "", lang: "", font: "", retro: "", letters: "", text_size: "", png, visible: None, boxes: None, metas: None, titles: None, probe: None }
    }
}

pub struct Batch {
    child: Child,
    stdin: Option<ChildStdin>,
    /// None once it has ended.
    stdout: Option<BufReader<ChildStdout>>,
    end_within: Duration,
    jobs: usize,
    pictures: bool,
    /// The last lines it wrote to stderr, for the message when it paints nothing any more, and the thread that reads them:
    /// done once nothing holds that pipe open.
    said_last: (Arc<Mutex<VecDeque<String>>>, std::thread::JoinHandle<()>),
    data: Option<Data>,
}

/// The data folder of a batch's process as its start left it. A job may write there (a hint that is shown once notes
/// that it was), and the next one would then not be painted as by a run of its own.
struct Data {
    live: PathBuf,
    /// Every entry under `live` by its path below it, with what a file holds; None: a folder.
    entries: BTreeMap<PathBuf, Option<Vec<u8>>>,
}

impl Data {
    fn keep(live: PathBuf) -> Data {
        let entries = below(&live)
            .into_iter()
            .map(|rel| {
                let path = live.join(&rel);
                let holds = path.is_file().then(|| std::fs::read(&path).expect("read the data folder"));
                (rel, holds)
            })
            .collect();
        Data { live, entries }
    }

    /// What a job added goes; what it changed or removed comes back. Contents are compared: a change of the same length
    /// can fall into the same tick of the file system's clock, which leaves its time as it was.
    fn restore(&self) {
        // Backwards: what is in a folder before the folder.
        for rel in below(&self.live).into_iter().rev() {
            if !self.entries.contains_key(&rel) {
                let path = self.live.join(rel);
                let folder = path.symlink_metadata().is_ok_and(|m| m.is_dir());
                let gone = if folder { std::fs::remove_dir(&path) } else { std::fs::remove_file(&path) };
                gone.expect("what a job added to the data folder goes");
            }
        }
        for (rel, kept) in &self.entries {
            let path = self.live.join(rel);
            match kept {
                None => std::fs::create_dir_all(&path).expect("a folder of the data folder comes back"),
                Some(was) if std::fs::read(&path).ok().as_ref() != Some(was) => {
                    std::fs::write(&path, was).expect("a file of the data folder comes back");
                }
                Some(_) => {}
            }
        }
    }
}

/// Every file and folder under `dir`, by its path below it, a folder before what is in it.
fn below(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![PathBuf::new()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(dir.join(&folder)).into_iter().flatten().flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let rel = folder.join(entry.file_name());
            if kind.is_dir() {
                folders.push(rel.clone());
            } else if !kind.is_file() && !kind.is_symlink() {
                continue;
            }
            found.push(rel);
        }
    }
    found.sort();
    found
}

impl Batch {
    /// `cmd`: pocket-ui with the environment every job of it shares. A recorder that a variable switches on
    /// (`POCKETUI_META_LINES`, `POCKETUI_TITLE_BLOCKS`, `POCKETUI_NAV_PROBE`) needs that variable set here too. `pictures`:
    /// every job writes its PNG; else none is encoded.
    pub fn start(mut cmd: Command, pictures: bool) -> Batch {
        let data = cmd.get_envs().find(|(k, _)| *k == "POCKETUI_DATA").and_then(|(_, v)| v).map(PathBuf::from);
        let end_within = cmd.get_envs().find(|(k, _)| *k == "BATCH_END_MS").and_then(|(_, v)| v?.to_str()?.parse().ok());
        let end_within = end_within.map_or(END, Duration::from_millis);
        let mut child = cmd
            .args(["--snapshot-batch", "/dev/stdin"])
            .env("POCKETUI_SNAPSHOT_PNG", if pictures { "1" } else { "0" })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run pocket-ui");
        let stdin = child.stdin.take();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let stderr = BufReader::new(child.stderr.take().unwrap());
        let said = Arc::new(Mutex::new(VecDeque::new()));
        let into = said.clone();
        let reader = std::thread::spawn(move || {
            for line in stderr.split(b'\n').map_while(Result::ok) {
                let mut last = into.lock().unwrap();
                if last.len() == 12 {
                    last.pop_front();
                }
                last.push_back(String::from_utf8_lossy(&line).into_owned());
            }
        });
        // Its start is over once it asks for jobs: what the data folder holds then is what every job finds. A process that
        // ends before that says so to the first job.
        let mut line = Vec::new();
        while stdout.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) && line != b"batch-ready\n" {
            line.clear();
        }
        let data = data.filter(|_| line == b"batch-ready\n").map(Data::keep);
        Batch { child, stdin, stdout: Some(stdout), end_within, jobs: 0, pictures, said_last: (said, reader), data }
    }

    /// Paints `line`. Ok: it said once that it painted the page (and wrote its picture, or left it out), then that the job is
    /// done. Err: the process ended or said neither; this batch paints nothing any more.
    pub fn paint(&mut self, line: &Line) -> Result<(), String> {
        let path = |p: Option<&Path>| p.map(|p| p.display().to_string()).unwrap_or_default();
        let extra = |name: &str, p: Option<&Path>| p.map(|p| format!("\t{name}={}", p.display())).unwrap_or_default();
        let job = format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}{}{}{}\n",
            line.state, line.resolution, line.lang, line.font, line.retro, line.letters, line.text_size, line.png.display(),
            path(line.visible), path(line.boxes), extra("metas", line.metas), extra("titles", line.titles), extra("probe", line.probe),
        );
        let (Some(stdin), Some(stdout)) = (self.stdin.as_mut(), self.stdout.as_mut()) else { return Err("the batch has ended".into()) };
        if let Some(data) = &self.data {
            data.restore();
        }
        self.jobs += 1;
        let (done, painted) = (format!("batch-done {}", self.jobs), format!("{} {}", if self.pictures { "wrote" } else { "no png" }, line.png.display()));
        let sent = stdin.write_all(job.as_bytes()).and_then(|()| stdin.flush());
        let mut said = 0;
        let mut out = Vec::new();
        while sent.is_ok() {
            out.clear();
            if stdout.read_until(b'\n', &mut out).map_or(true, |n| n == 0) {
                break;
            }
            let text = String::from_utf8_lossy(&out);
            let text = text.trim_end_matches('\n');
            if text == painted {
                said += 1;
            } else if text == done {
                if said == 1 && line.png.exists() == self.pictures {
                    return Ok(());
                }
                self.stop();
                return Err(format!("said {painted:?} {said} times, its file is {}", if line.png.exists() { "there" } else { "not there" }));
            }
        }
        self.stop();
        Err(format!("the batch process ended: {}", self.said()))
    }

    /// The last lines of what it wrote to stderr. A process it started and left behind holds that pipe open: waits no
    /// longer than `end_within`, and says what was read by then.
    fn said(&self) -> String {
        let (said, reader) = &self.said_last;
        let until = Instant::now() + self.end_within;
        while !reader.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
        Vec::from(said.lock().unwrap().clone()).join(" / ")
    }

    /// After a job that failed: nothing more is asked of it, and how it ends says nothing.
    fn stop(&mut self) {
        (self.stdin, self.stdout) = (None, None);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// The end of its jobs: it cleans up after itself and leaves with success, within `end_within`.
    fn end(&mut self) -> Result<(), String> {
        let Some(mut rest) = self.stdout.take() else { return Ok(()) };
        self.stdin = None;
        // What it still says is read meanwhile: on a full pipe it would never leave.
        std::thread::spawn(move || std::io::copy(&mut rest, &mut std::io::sink()));
        let until = Instant::now() + self.end_within;
        let status = loop {
            if let Some(status) = self.child.try_wait().map_err(|e| format!("wait for the batch: {e}"))? {
                break status;
            }
            if Instant::now() >= until {
                self.stop();
                return Err(format!("the batch did not leave within {:?} of its last job", self.end_within));
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        if status.success() {
            return Ok(());
        }
        Err(format!("the batch ended with {status}: {}", self.said()))
    }
}

/// A batch that ends badly fails its test, also when every job was painted.
impl Drop for Batch {
    fn drop(&mut self) {
        if let Err(why) = self.end() {
            // A test that already fails says why; a second panic would end the whole run.
            if !std::thread::panicking() {
                panic!("{why}");
            }
        }
    }
}

/// Paints every case of `order` once, on `workers()` threads: every worker its own share, the same cases in the same order
/// on every run, with a state of its own (its batch). `workers` is asked once: a count that changed between two answers
/// would leave cases out. Panics unless as many cases were painted as there are.
pub fn spread<S: Default>(order: &[usize], workers: impl FnOnce() -> usize, paint: impl Fn(&mut S, usize) + Sync) {
    let workers = workers();
    let painted = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for worker in 0..workers {
            let (paint, painted) = (&paint, &painted);
            s.spawn(move || {
                let mut state = S::default();
                for &case in order.iter().skip(worker).step_by(workers) {
                    paint(&mut state, case);
                    painted.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
    });
    assert_eq!(painted.load(Ordering::Relaxed), order.len(), "cases painted, cases there are");
}

/// `POCKETUI_BATCH_CHECK=1`: every job is painted by its own process too, and the records must be the same.
pub fn check() -> bool {
    std::env::var_os("POCKETUI_BATCH_CHECK").is_some_and(|v| v == "1")
}
