//! Admission for the largest concurrent allocations. MemAvailable includes
//! the effects of the shelf, native core and helpers in other processes.
const MIB: u64 = 1 << 20;
const RESERVE: u64 = 16 * MIB;

#[cfg(test)]
thread_local! {
    pub static SAMPLE: std::cell::Cell<Option<(u64,u64,u64)>> = const { std::cell::Cell::new(None) };
}

fn sample() -> Option<(u64, u64, u64)> {
    #[cfg(test)]
    if let Some(s) = SAMPLE.with(|v| v.get()) { return Some(s); }
    let mem = std::fs::read_to_string("/proc/meminfo").ok()?;
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let field = |text: &str, name: &str| {
        text.lines().find_map(|s| s.strip_prefix(name))?.split_whitespace().next()?.parse::<u64>().ok()?.checked_mul(1024)
    };
    // Older kernels only report free pages and the inactive file cache.
    let available = field(&mem, "MemAvailable:").or_else(|| {
        field(&mem, "MemFree:")?.checked_add(field(&mem, "Inactive(file):")? / 2)
    })?;
    Some((field(&mem, "MemTotal:")?, available, field(&status, "VmRSS:")?))
}

pub fn room(extra: u64) -> bool {
    let Some((total, available, rss)) = sample() else { return false };
    let need = extra.saturating_add(RESERVE);
    available >= need && total.saturating_sub(rss) >= need
}

pub fn state(size: usize) -> bool {
    // Incoming state, rollback state, two memory snapshots, video and rewind.
    room((size as u64).saturating_mul(2).saturating_add(12 * MIB))
}

pub fn network() -> bool {
    room(24 * MIB)
}

/// Only sample memory when a worker is due. A refused attempt must also
/// advance its poll deadline, even when it never reached the Wi-Fi check.
pub fn admit_download(next: &mut Option<std::time::Instant>) -> bool {
    let now = std::time::Instant::now();
    if next.is_some_and(|t| t > now) { return false; }
    if network() { return true; }
    *next = Some(now + std::time::Duration::from_secs(30));
    false
}
