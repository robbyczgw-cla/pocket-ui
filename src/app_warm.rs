//! Part of the pocket-ui binary: the App's side of `pocket_ui::warm_notice`.
//!
//! On fanless Linux handhelds, spawns one low-overhead background thread that reads
//! `perf_fan::hottest_zone` every `warm_notice::EVERY` while the device is awake and posts
//! `UserEvent::WarmSample` to the UI thread. When `warm_notice::Guard` confirms sustained warmth
//! outside a game's initial grace window, shows the gentle note once per session and stops the
//! background thread cleanly.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use pocket_ui::control;
use pocket_ui::warm_notice;

use super::{App, Running};

/// Session state for the gentle warm-handheld notice.
pub(crate) struct WarmUi {
    guard: Option<warm_notice::Guard>,
    awake: Arc<AtomicBool>,
    stop: Arc<(Mutex<bool>, Condvar)>,
    pending_shelf_toast: bool,
}

impl WarmUi {
    pub(crate) fn new() -> Self {
        Self {
            guard: warm_notice::threshold().map(warm_notice::Guard::new),
            awake: Arc::new(AtomicBool::new(true)),
            stop: Arc::new((Mutex::new(false), Condvar::new())),
            pending_shelf_toast: false,
        }
    }

    fn stop(&self) {
        if let Ok(mut stopped) = self.stop.0.lock() {
            *stopped = true;
            self.stop.1.notify_all();
        }
    }
}

impl Drop for WarmUi {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Computes `game_elapsed` for `warm_notice::Guard::observe`: once a game is running, its own
/// `Running::started` elapsed time wins (even while `launch_at` remains set until exit); only a
/// launch that has not yet spawned `Running` counts as `Duration::ZERO`.
fn game_elapsed_for(running_elapsed: Option<Duration>, launching: bool) -> Option<Duration> {
    if let Some(elapsed) = running_elapsed {
        Some(elapsed)
    } else if launching {
        Some(Duration::ZERO)
    } else {
        None
    }
}

/// Whether a thermal sample should wait because the pause menu is covering a running game without
/// Quick settings on top. When START opens Quick settings from the pause menu, `self.menu` stays
/// populated, so Quick settings must still be allowed to show the toast.
fn pause_menu_hides_notice(menu_open: bool, quick_open: bool) -> bool {
    menu_open && !quick_open
}

impl App {
    /// Starts the thermal polling thread on fanless Linux handhelds (no-op on fanned handhelds,
    /// desktop, Android, snapshots, and mock runs).
    pub(crate) fn warm_start(&self) {
        #[cfg(target_os = "linux")]
        {
            if self.warm.guard.is_none() || pocket_ui::proc::mock() {
                return;
            }
            let awake = self.warm.awake.clone();
            let stop = self.warm.stop.clone();
            let proxy = self.proxy.clone();
            let _ = std::thread::Builder::new().name("warm-notice".into()).spawn(move || {
                loop {
                    let stopped = match stop.0.lock() {
                        Ok(guard) => match stop.1.wait_timeout_while(guard, warm_notice::EVERY, |s| !*s) {
                            Ok((g, _)) => *g,
                            Err(poisoned) => *poisoned.into_inner().0,
                        },
                        Err(_) => true,
                    };
                    if stopped {
                        break;
                    }
                    if !awake.load(Ordering::Relaxed) {
                        continue;
                    }
                    let temp = pocket_ui::perf_fan::hottest_zone(std::path::Path::new("/"));
                    if proxy.send_event(super::UserEvent::WarmSample(temp)).is_err() {
                        break;
                    }
                }
            });
        }
    }

    /// Handles one thermal sample posted by the background thread.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn warm_sample(&mut self, temp_mc: Option<i64>) {
        if pause_menu_hides_notice(self.menu.is_some(), self.sys.is_open()) {
            if let Some(guard) = self.warm.guard.as_mut() {
                guard.reset_streak();
            }
            return;
        }
        let asleep = self.sleep.state() != pocket_ui::sleep::State::Awake;
        let game_elapsed = game_elapsed_for(
            self.running.as_ref().map(|r| r.started.elapsed()),
            self.launch_at.is_some() || self.pending_launch.is_some(),
        );
        let Some(guard) = self.warm.guard.as_mut() else {
            return;
        };
        if !guard.observe(temp_mc, game_elapsed, asleep) {
            return;
        }
        let threshold_mc = guard.threshold_mc();
        self.warm.stop();
        println!("warm_notice: handheld reached threshold ({threshold_mc} mC), showing gentle note");
        if self.running.as_ref().is_some_and(Running::hosted) {
            if !self.sys.is_open() && control::pocket_core(&format!("note {}", warm_notice::NOTE)) {
                return;
            }
            if self.sys.is_open() && self.toast.is_none() {
                self.show_warm_toast();
                return;
            }
            self.warm.pending_shelf_toast = true;
        } else if self.warm_can_show_on_shelf() {
            self.show_warm_toast();
        } else {
            self.warm.pending_shelf_toast = true;
        }
    }

    /// True only when the player is back on the free shelf (not in a game, launching, asleep,
    /// covered by Settings/menus/notices, or already showing another toast).
    fn warm_can_show_on_shelf(&self) -> bool {
        self.sleep.state() == pocket_ui::sleep::State::Awake
            && self.running.is_none()
            && self.launch_at.is_none()
            && self.pending_launch.is_none()
            && self.switch_to.is_none()
            && self.reapply.is_none()
            && self.toast.is_none()
            && self.shelf_alone()
    }

    /// Keeps the background thread's awake flag in sync and delivers a deferred shelf toast once
    /// the shelf is free.
    pub(crate) fn warm_tick(&mut self) {
        let awake = self.sleep.state() == pocket_ui::sleep::State::Awake;
        let was_awake = self.warm.awake.swap(awake, Ordering::Relaxed);
        if was_awake && !awake {
            if let Some(guard) = self.warm.guard.as_mut() {
                guard.reset_streak();
            }
        }
        if self.warm.pending_shelf_toast && self.warm_can_show_on_shelf() {
            self.warm.pending_shelf_toast = false;
            self.show_warm_toast();
        }
    }

    fn show_warm_toast(&mut self) {
        self.toast = Some((warm_notice::NOTE.to_string(), Instant::now()));
        self.toast_over_page = true;
        self.request_redraw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_elapsed_wins_even_while_launch_at_remains_set() {
        let mut g = warm_notice::Guard::new(75_000);
        // Launch preparation (no Running yet): treated as 0 s, inside grace window.
        assert_eq!(game_elapsed_for(None, true), Some(Duration::ZERO));
        assert!(!g.observe(Some(78_000), game_elapsed_for(None, true), false));
        // Running game with launch_at still populated: uses Running::started elapsed time.
        let past_grace = game_elapsed_for(Some(warm_notice::GAME_GRACE), true);
        assert_eq!(past_grace, Some(warm_notice::GAME_GRACE));
        assert!(!g.observe(Some(78_000), past_grace, false));
        let later = game_elapsed_for(Some(warm_notice::GAME_GRACE + warm_notice::EVERY), true);
        assert!(g.observe(Some(78_000), later, false));
        assert!(g.fired());
        // Neither running nor launching: shelf (None).
        assert_eq!(game_elapsed_for(None, false), None);
    }

    #[test]
    fn quick_settings_over_pause_menu_does_not_hide_notice() {
        assert!(pause_menu_hides_notice(true, false));
        assert!(!pause_menu_hides_notice(true, true));
        assert!(!pause_menu_hides_notice(false, true));
        assert!(!pause_menu_hides_notice(false, false));
    }
}
