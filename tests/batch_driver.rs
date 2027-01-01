//! The driver of `--snapshot-batch` (`common/batch.rs`), against a shell script that speaks its protocol and does what a
//! pocket-ui gone wrong could: it writes to its data folder, ends badly, stays, or says more than a pipe holds.

#[path = "common/batch.rs"]
mod batch;

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A batch whose every job runs `job` and which runs `end` once no more jobs come. `dir/data` is its data folder.
fn fake(dir: &Path, job: &str, end: &str, end_within_ms: u64) -> batch::Batch {
    let data = dir.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let script = format!(
        r#"cp -p "$POCKETUI_DATA/hint" "$OUT/as-started" 2>/dev/null
printf 'batch-ready\n'
n=0
while IFS= read -r line; do
  n=$((n+1))
  {job}
  printf 'no png %s\nbatch-done %s\n' "$(printf '%s' "$line" | cut -f8)" "$n"
done
{end}
"#
    );
    let mut cmd = Command::new("sh");
    cmd.args(["-c", &script, "pocket-ui"]).env("POCKETUI_DATA", &data).env("OUT", dir).env("BATCH_END_MS", end_within_ms.to_string());
    batch::Batch::start(cmd, false)
}

fn paint(batch: &mut batch::Batch) {
    batch.paint(&batch::Line { png: Path::new("/no/picture.png"), ..batch::Line::default() }).unwrap();
}

/// What dropping `batch` after one job panics with; None: nothing.
fn end_of(end: &str, end_within_ms: u64) -> Option<String> {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("data")).unwrap();
    let mut batch = fake(dir.path(), ":", end, end_within_ms);
    paint(&mut batch);
    let why = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(batch))).err()?;
    Some(why.downcast_ref::<String>().cloned().unwrap_or_default())
}

#[test]
fn every_job_finds_the_data_folder_as_the_start_left_it() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir(&data).unwrap();
    std::fs::write(data.join("hint"), "aaaa").unwrap();
    std::fs::write(data.join("list"), "kept").unwrap();
    // Each job notes what it finds, then changes the hint without changing its length or its time, removes a file and adds one.
    let job = r#"{ ls "$POCKETUI_DATA"; cat "$POCKETUI_DATA/hint"; echo; } >> "$OUT/found"
  printf bbbb > "$POCKETUI_DATA/hint"; touch -r "$OUT/as-started" "$POCKETUI_DATA/hint"
  rm "$POCKETUI_DATA/list"; : > "$POCKETUI_DATA/new""#;
    let mut batch = fake(dir.path(), job, ":", 20_000);
    paint(&mut batch);
    paint(&mut batch);
    assert_eq!(std::fs::read_to_string(dir.path().join("found")).unwrap(), "hint\nlist\naaaa\n".repeat(2));
}

#[test]
fn a_batch_that_leaves_with_an_error_after_its_last_job_fails() {
    let why = end_of("exit 42", 20_000).expect("painted every job, then left with 42");
    assert!(why.contains("exit status: 42"), "{why}");
}

#[test]
fn a_batch_that_crashes_after_its_last_job_fails() {
    let why = end_of("kill -ABRT $$", 20_000).expect("painted every job, then aborted");
    assert!(why.contains("SIGABRT"), "{why}");
}

#[test]
fn a_batch_that_does_not_leave_fails_in_time() {
    let why = end_of("exec sleep 10", 500).expect("painted every job, then stayed");
    assert!(why.contains("did not leave"), "{why}");
}

#[test]
fn what_a_batch_says_at_its_end_is_read() {
    // Far more than a pipe holds: unread, it would wait for a reader for ever.
    assert_eq!(end_of("head -c 1000000 /dev/zero; exit 0", 20_000), None);
}

/// A process the batch started and left behind holds its stderr for 6 seconds: the message doesn't wait for that.
const LEFT_BEHIND: &str = "sleep 6 >/dev/null & echo gone >&2; exit 3";

#[test]
fn a_bad_end_is_told_while_a_process_left_behind_holds_stderr() {
    let started = Instant::now();
    let why = end_of(LEFT_BEHIND, 500).expect("painted every job, then left with 3");
    assert!(why.contains("exit status: 3") && why.contains("gone"), "{why}");
    assert!(started.elapsed() < Duration::from_secs(4), "{:?}", started.elapsed());
}

#[test]
fn a_failed_job_is_told_while_a_process_left_behind_holds_stderr() {
    let dir = tempfile::tempdir().unwrap();
    let mut batch = fake(dir.path(), LEFT_BEHIND, ":", 500);
    let started = Instant::now();
    let why = batch.paint(&batch::Line { png: Path::new("/no/picture.png"), ..batch::Line::default() }).unwrap_err();
    assert!(why.contains("the batch process ended") && why.contains("gone"), "{why}");
    assert!(started.elapsed() < Duration::from_secs(4), "{:?}", started.elapsed());
}

#[test]
fn every_case_is_painted_once_when_the_cpu_count_changes() {
    let order: Vec<usize> = (0..100).collect();
    let (asked, painted) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
    let cpus = || if asked.fetch_add(1, Ordering::Relaxed) == 0 { 3 } else { 4 };
    batch::spread::<()>(&order, cpus, |_, case| painted.lock().unwrap().push(case));
    let mut painted = painted.into_inner().unwrap();
    painted.sort_unstable();
    assert_eq!(painted, order);
}
