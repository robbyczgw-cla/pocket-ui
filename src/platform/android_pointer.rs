//! Android can deliver a complete touch between two emulation ticks.
#[derive(Default)]
pub struct Pointer {
    held: Option<(i16, i16)>,
    pending: Option<(i16, i16)>,
}
impl Pointer {
    pub fn event(&mut self, point: Option<(i16, i16)>) {
        self.held = point;
        if point.is_some() { self.pending = point; }
    }
    pub fn sample(&mut self) -> Option<(i16, i16)> {
        let point = self.held.or(self.pending);
        self.pending = None;
        point
    }
    pub fn clear(&mut self) { *self = Self::default(); }
}

/// A split DS or 3DS game's two screens changed places (the layout button, L3 on a 3DS, the paused deck's Swap): the
/// touch panel the stylus was on no longer shows the console's touch screen. Whatever finger held it lets go, with its
/// point and a quick tap still pending, before the next core tick; only a finger that comes down again on the panel that
/// now shows the touch screen presses.
pub fn screens_swapped(pointer: &mut Pointer, finger: &mut Option<i32>) {
    pointer.clear();
    *finger = None;
}

#[cfg(test)]
mod tests {
    use super::Pointer;
    #[test]
    fn quick_ds_touch_reaches_one_core_tick_and_then_releases() {
        let mut touch = Pointer::default();
        touch.event(Some((1234, 20000)));
        touch.event(None);
        assert_eq!(touch.sample(), Some((1234, 20000)), "a complete tap between video frames vanished");
        assert_eq!(touch.sample(), None, "a quick tap stayed held");
    }
    #[test]
    fn held_ds_touch_moves_and_cancel_does_not_tap_the_next_game_frame() {
        let mut touch = Pointer::default();
        touch.event(Some((100, 200)));
        assert_eq!(touch.sample(), Some((100, 200)));
        assert_eq!(touch.sample(), Some((100, 200)));
        touch.event(Some((300, 400)));
        assert_eq!(touch.sample(), Some((300, 400)));
        touch.event(None);
        assert_eq!(touch.sample(), None);
        touch.event(Some((500, 600)));
        touch.clear();
        assert_eq!(touch.sample(), None, "pause or cancellation left a phantom stylus press");
    }

    /// Both directions on a DS and on a 3DS (Azahar's stacked picture): a finger resting on the second display's touch
    /// screen when the screens swap, a late UP from that panel, and a new finger on the panel that now shows it.
    #[test]
    fn a_swap_lets_the_resting_stylus_go_before_the_next_core_tick() {
        use crate::ds_dual::{fit, lower_touch_for, phase, DualProfile, Half, LOWER_FINGER};
        use super::screens_swapped;
        for (profile, picture) in [(DualProfile::Nds, (256, 192)), (DualProfile::N3ds, (320, 240))] {
            let panel = fit((1280, 960), picture);
            let lower = Some((Half::Bottom, panel));
            let mut touch = Pointer::default();
            let mut finger = None;
            // A finger rests on the touch screen shown on the second display.
            let (holder, ev) = lower_touch_for(profile, finger, 0, (640.0, 480.0), phase::DOWN, false, lower);
            finger = holder;
            touch.event(ev.expect("down presses"));
            assert!(touch.sample().is_some(), "{profile:?}: pressed");
            // The screens swap: the second display now shows the upper screen, which has no touch.
            screens_swapped(&mut touch, &mut finger);
            assert_eq!(touch.sample(), None, "{profile:?}: the first core tick after the swap must have no stylus");
            assert_eq!(finger, None, "{profile:?}: the old finger no longer holds the stylus");
            // The old panel's late UP changes nothing.
            let upper = Some((Half::Top, panel));
            let (holder, ev) = lower_touch_for(profile, finger, 0, (640.0, 480.0), phase::UP, false, upper);
            assert_eq!((holder, ev), (None, None), "{profile:?}: a late UP neither presses nor holds");
            // Swapped back, a new finger on the touch screen takes the stylus at once.
            let (holder, ev) = lower_touch_for(profile, holder, 1, (600.0, 400.0), phase::DOWN, false, lower);
            assert_eq!(holder, Some(1 | LOWER_FINGER), "{profile:?}: a new finger takes the stylus");
            touch.event(ev.expect("down presses"));
            assert!(touch.sample().is_some());
            // A quick tap still pending when the screens swap is dropped too.
            touch.event(Some((10, 10)));
            touch.event(None);
            let mut held = holder;
            screens_swapped(&mut touch, &mut held);
            assert_eq!(touch.sample(), None, "{profile:?}: a pending tap does not land on the other screen");
        }
    }
}
