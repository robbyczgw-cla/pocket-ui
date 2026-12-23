//! Keep VBlank waits from lowering the clock between GBA frames. Both Cortex-A7 cores
//! share one policy. Respect its current ceiling and change just one setting at a time.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use super::video::{LookScope, PictureLook};

#[derive(Default)]
pub struct GameClock {
    policy: Option<PathBuf>,
    restore: Option<(PathBuf, String)>,
}

fn write(path: &Path, value: &str) -> std::io::Result<()> {
    // Never create a missing attribute.
    fs::OpenOptions::new().write(true).truncate(true).open(path)?.write_all(value.as_bytes())
}

impl GameClock {
    pub fn device() -> Self {
        if cfg!(all(target_os = "linux", target_arch = "arm", not(test))) {
            Self::at(Path::new("/sys/devices/system/cpu/cpu0/cpufreq"))
        } else {
            Self::default()
        }
    }

    pub(super) fn at(policy: &Path) -> Self {
        Self { policy: Some(policy.to_owned()), restore: None }
    }

    pub fn play(&mut self, scope: LookScope, look: PictureLook) {
        if scope != LookScope::Gba || look != PictureLook::PixelTransparency {
            self.pause();
            return;
        }
        let Some(dir) = &self.policy else { return };
        if self.restore.is_some() {
            return;
        }
        let governor = dir.join("scaling_governor");
        let current = fs::read_to_string(&governor).unwrap_or_default();
        if current.trim() == "performance" {
            return;
        }

        // Raising the floor preserves the governor and its settings, including a userspace target.
        let min = dir.join("scaling_min_freq");
        if let (Ok(old), Ok(max)) = (fs::read_to_string(&min), fs::read_to_string(dir.join("scaling_max_freq"))) {
            if let (Ok(lo), Ok(hi)) = (old.trim().parse::<u32>(), max.trim().parse::<u32>()) {
                if lo == hi && hi > 0 {
                    return;
                }
                if lo > 0 && lo < hi && write(&min, &max).is_ok() {
                    self.restore = Some((min, old));
                    return;
                }
            }
        }

        // Some kernels expose a writable governor but no writable floor.
        if matches!(current.trim(), "ondemand" | "conservative" | "schedutil" | "powersave")
            && write(&governor, "performance\n").is_ok()
        {
            self.restore = Some((governor, current));
        }
    }

    /// Read once after benchmark warmup, outside the timed frames.
    pub fn sample(&self) -> Option<String> {
        let dir = self.policy.as_ref()?;
        let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap_or_else(|_| "?".into()).trim().to_owned();
        Some(format!(
            "cpufreq governor={} min={} max={} current={}",
            read("scaling_governor"), read("scaling_min_freq"), read("scaling_max_freq"), read("scaling_cur_freq")
        ))
    }

    pub fn pause(&mut self) {
        if let Some((path, value)) = &self.restore {
            if let Err(e) = write(path, value) {
                crate::log(&format!("player: cannot restore {}: {e}", path.display()));
                return;
            }
            self.restore = None;
        }
    }
}

impl Drop for GameClock {
    fn drop(&mut self) {
        self.pause();
    }
}
