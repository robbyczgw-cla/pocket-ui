//! Progress belongs to the upload, including the gaps between HTTP pieces.
//! A worker wakes the page on changes. No polling thread or idle timer.
use std::io::{self, Read};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use super::Shared;

const INTERVAL: Duration = Duration::from_millis(150);
const STALLED: Duration = Duration::from_secs(1);
const HIDE: Duration = Duration::from_secs(6);

#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub name: String,
    pub system: String,
    pub bytes: u64,
    pub total: u64,
    pub per_second: u64,
    pub saved: usize,
    pub finished: bool,
}

struct Meter {
    id: u64,
    status: Status,
    last: Instant,
    sample: (Instant, u64),
}

impl Meter {
    fn record(&mut self, bytes: u64, now: Instant) -> bool {
        let elapsed = now.duration_since(self.sample.0);
        let rollback = bytes < self.status.bytes;
        let first = self.status.bytes == 0 && bytes > 0;
        self.last = now;
        self.status.bytes = bytes;
        if rollback || elapsed >= INTERVAL {
            self.status.per_second = if rollback { 0 } else {
                ((bytes - self.sample.1) as f64 / elapsed.as_secs_f64()).round() as u64
            };
            self.sample = (now, bytes);
            true
        } else {
            first
        }
    }
}

#[derive(Default)]
pub(super) struct Session {
    next: u64,
    active: Vec<Meter>,
    last_saved: Option<Status>,
}

impl Session {
    pub(super) fn reset(&mut self) {
        self.active.clear();
        self.last_saved = None;
    }

    fn count(&self) -> usize {
        self.last_saved.as_ref().map_or(0, |s| s.saved)
    }
}

impl Shared {
    /// Keep a steady file in front during parallel uploads. A browser that
    /// disappeared leaves no moving display or timer behind.
    pub fn transfer(&self, now: Instant) -> (Option<Status>, Option<Instant>) {
        let session = self.transfers.lock().unwrap();
        let active = session.active.iter().find(|m| now.saturating_duration_since(m.last) < STALLED)
            .or_else(|| session.active.iter().find(|m| now.saturating_duration_since(m.last) < HIDE));
        if let Some(m) = active {
            let mut s = m.status.clone();
            s.saved = session.count();
            let next = if now < m.last + STALLED { m.last + STALLED } else {
                s.per_second = 0;
                m.last + HIDE
            };
            (Some(s), Some(next))
        } else {
            (session.last_saved.clone(), None)
        }
    }
}

/// Dropping an unfinished upload withdraws it, including cancellation, expiry
/// and rejection during the final checks. Only placement increments the count.
pub(super) struct Upload {
    shared: Arc<Shared>,
    id: u64,
}

impl Upload {
    pub(super) fn begin(shared: &Arc<Shared>, target: &Path, system: &str, total: u64) -> Self {
        let mut session = shared.transfers.lock().unwrap();
        session.next += 1;
        let id = session.next;
        let now = Instant::now();
        let status = Status {
            name: target.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            system: system.to_uppercase(), bytes: 0, total, per_second: 0, saved: 0, finished: false,
        };
        session.active.push(Meter { id, status, last: now, sample: (now, 0) });
        drop(session);
        shared.notify();
        Self { shared: shared.clone(), id }
    }

    pub(super) fn reader<'a>(&'a self, body: &'a mut impl Read, offset: u64) -> impl Read + 'a {
        Counting { upload: self, body, bytes: offset }
    }

    pub(super) fn record(&self, bytes: u64) {
        let mut session = self.shared.transfers.lock().unwrap();
        let changed = session.active.iter_mut().find(|m| m.id == self.id)
            .is_some_and(|m| m.record(bytes, Instant::now()));
        drop(session);
        if changed { self.shared.notify(); }
    }

    pub(super) fn saved(&self) { self.end(true); }

    fn end(&self, saved: bool) {
        let mut session = self.shared.transfers.lock().unwrap();
        let Some(i) = session.active.iter().position(|m| m.id == self.id) else { return };
        let mut s = session.active.remove(i).status;
        if saved {
            s.finished = true;
            s.saved = session.count() + 1;
            session.last_saved = Some(s);
        }
        drop(session);
        self.shared.notify();
    }
}

impl Drop for Upload {
    fn drop(&mut self) { self.end(false); }
}

struct Counting<'a, R> {
    upload: &'a Upload,
    body: &'a mut R,
    bytes: u64,
}

impl<R: Read> Read for Counting<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.body.read(buf)?;
        if n > 0 {
            self.bytes += n as u64;
            self.upload.record(self.bytes);
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn live_transfer_rate_tracks_recent_bytes_and_forgets_retries() {
        let dir = crate::testutil::TestDir::new("web-meter");
        let shared = Shared::new(dir.to_path_buf(), PathBuf::new(), super::super::Prefs::default());
        let upload = Upload::begin(&shared, Path::new("Clouds.gba"), "gba", 2_000_000);
        let data = vec![3; 1_000_000];
        let rates = {
            let mut session = shared.transfers.lock().unwrap();
            let meter = &mut session.active[0];
            let start = meter.last;
            [(200, 200_000), (400, 800_000), (450, 200_000)].map(|(ms, bytes)| {
                meter.record(bytes, start + Duration::from_millis(ms));
                meter.status.per_second
            })
        };
        assert_eq!(rates, [1_000_000, 3_000_000, 0]);
        upload.reader(&mut &data[..], 200_000).read_exact(&mut vec![0; 1_000_000]).unwrap();
        assert_eq!(shared.transfer(Instant::now()).0.unwrap().bytes, 1_200_000);
        drop(upload);
        assert_eq!(shared.transfer(Instant::now()), (None, None));
    }
}
