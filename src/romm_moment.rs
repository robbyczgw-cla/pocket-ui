//! RomM launch timing. All times are elapsed durations supplied by the caller.
use std::time::Duration;

pub const WAKE_GRACE: Duration = Duration::from_secs(15);
pub const SAVES_BEFORE_START: Duration = Duration::from_secs(5);
pub const CONTINUE_BEFORE_START: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Wait(Duration),
    Sync(Duration),
    Local,
}

/// The grace window decides whether to wait at launch. Crossing its end while
/// waiting does not start a new budget or cut an existing one short.
#[derive(Clone, Copy)]
pub struct Launch {
    may_wait: bool,
    budget: Duration,
}

impl Launch {
    pub fn new(awake: Duration, wifi: bool, configured: bool, resume: bool) -> Self {
        Self {
            may_wait: awake < WAKE_GRACE && wifi && configured,
            budget: if resume { CONTINUE_BEFORE_START } else { SAVES_BEFORE_START },
        }
    }

    pub fn step(self, elapsed: Duration, route: bool, skip: bool) -> Step {
        let left = self.budget.saturating_sub(elapsed);
        if skip || left.is_zero() {
            Step::Local
        } else if route {
            Step::Sync(left)
        } else if self.may_wait {
            Step::Wait(left)
        } else {
            Step::Local
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Duration as D;

    #[test]
    fn route_wait_is_part_of_the_launch_budget() {
        // Age at launch, radio, profile, Continue, route at, B at, end, remaining time.
        for (age, on, saved, resume, route, skip, end, left) in [
            (0, true, true, false, 0, None, 0, 5000),
            (0, true, true, false, 3000, None, 3000, 2000),
            (0, true, true, false, 6000, None, 5000, 0),
            (0, true, true, true, 6000, None, 6000, 2000),
            (0, true, true, true, 3000, None, 3000, 5000),
            (0, true, true, true, 9000, None, 8000, 0),
            (0, true, true, false, 9000, None, 5000, 0),
            (0, true, true, false, 5000, None, 5000, 0),
            (0, false, true, false, 3000, None, 0, 0),
            (0, true, false, false, 3000, None, 0, 0),
            (14999, true, true, false, 3000, None, 3000, 2000),
            (15000, true, true, false, 3000, None, 0, 0),
            (16000, true, true, true, 3000, None, 0, 0),
            (16000, false, false, true, 0, None, 0, 8000),
            (0, true, true, false, 3000, Some(500), 500, 0),
            (0, true, true, true, 500, Some(500), 500, 0),
        ] {
            let launch = Launch::new(D::from_millis(age), on, saved, resume);
            let result = (0..=9000).find_map(|ms| match launch.step(D::from_millis(ms), ms >= route, skip == Some(ms)) {
                Step::Wait(_) => None,
                Step::Sync(t) => Some((ms, t)),
                Step::Local => Some((ms, D::ZERO)),
            });
            assert_eq!(result, Some((end, D::from_millis(left))), "age {age}, route {route}, resume {resume}");
        }
    }
}
