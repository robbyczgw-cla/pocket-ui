package xyz.pocketui.app;

/**
 * Duplicate physical-key vs system-back callback suppression (`BackDedupe`). Runs on the JVM via
 * `scripts/android/test/java-reader-rule.sh`.
 */
public final class BackDedupeTest {
    private static void check(boolean ok, String why) {
        if (!ok) throw new AssertionError(why);
    }

    /** Simulates PocketBase / PlayerActivity dispatch: physical DOWN fires once; system callback checks 1-shot dedupe. */
    private static final class SimActivity {
        final BackDedupe dedupe = new BackDedupe();
        int fired;

        void physicalDown(long uptimeMs, int repeat) {
            boolean fresh = repeat == 0;
            dedupe.onPhysicalBack(uptimeMs, fresh);
            if (fresh) fired++;
        }

        void physicalUp(long uptimeMs) {
            dedupe.onPhysicalBack(uptimeMs, false);
        }

        void gestureProgress() {
            dedupe.onGestureProgress();
        }

        void systemBackCallback(long uptimeMs) {
            if (!dedupe.consumePhysicalBackDuplicate(uptimeMs)) fired++;
        }
    }

    public static void main(String[] args) {
        // 1. Genuine edge-swipe gesture with no prior physical Back key (even right after boot at t=0 / t=50).
        BackDedupe fresh = new BackDedupe();
        check(!fresh.consumePhysicalBackDuplicate(0), "fresh dedupe must not suppress at t=0");
        check(!fresh.consumePhysicalBackDuplicate(50), "fresh dedupe must not suppress early uptime");

        // 2. Physical KEYCODE_BACK DOWN + UP followed immediately by OnBackInvokedCallback fires EXACTLY ONCE.
        SimActivity a = new SimActivity();
        a.physicalDown(1000, 0);
        a.physicalUp(1040);
        a.systemBackCallback(1042);
        check(a.fired == 1, "physical Back + trailing OnBackInvokedCallback must fire once, got " + a.fired);

        // 3. 1-shot consumption: an intentional edge-swipe directly after the suppressed duplicate (still inside
        //    WINDOW_MS) MUST fire and must NOT be swallowed.
        a.systemBackCallback(1080);
        check(a.fired == 2, "intentional edge-swipe after consumed duplicate must fire immediately, got " + a.fired);

        // 4. Early callback ordering: if OnBackInvokedCallback arrives between DOWN and UP, consuming it must NOT
        //    be re-armed by the following ACTION_UP.
        SimActivity early = new SimActivity();
        early.physicalDown(1500, 0);
        early.systemBackCallback(1502);
        check(early.fired == 1, "early trailing callback suppressed");
        early.physicalUp(1540);
        early.systemBackCallback(1580);
        check(early.fired == 2, "ACTION_UP must not re-arm already-consumed duplicate suppression, got " + early.fired);

        // 5. Long-held physical Back (DOWN -> repeat -> UP 800 ms later -> OnBackInvokedCallback): still fires once,
        //    and a following edge-swipe still works immediately after.
        SimActivity held = new SimActivity();
        held.physicalDown(2000, 0);
        held.physicalDown(2450, 1);
        held.physicalUp(2800);
        held.systemBackCallback(2805);
        check(held.fired == 1, "held physical Back + trailing callback must fire once, got " + held.fired);
        held.systemBackCallback(2850);
        check(held.fired == 2, "edge-swipe after held physical Back must fire once duplicate was consumed, got " + held.fired);

        // 6. Two rapid intentional physical Back presses (80 ms apart) BOTH fire cleanly; each suppresses at most one trailing callback.
        SimActivity rapid = new SimActivity();
        rapid.physicalDown(3000, 0);
        rapid.physicalUp(3030);
        rapid.systemBackCallback(3032);
        rapid.physicalDown(3080, 0);
        rapid.physicalUp(3110);
        rapid.systemBackCallback(3112);
        check(rapid.fired == 2, "two rapid physical Back presses must both fire, got " + rapid.fired);
        // Immediate edge-swipe inside WINDOW_MS fires because the 2nd press's single pending duplicate was already consumed.
        rapid.systemBackCallback(3150);
        check(rapid.fired == 3, "edge-swipe right after 2nd press duplicate was consumed must fire, got " + rapid.fired);

        // 7. Physical Back with NO trailing callback (e.g. Android 13) expires at WINDOW_MS; and on API 34+ an
        //    edge-swipe gesture progress event clears pending suppression immediately.
        SimActivity noDup = new SimActivity();
        noDup.physicalDown(4000, 0);
        noDup.physicalUp(4030);
        noDup.systemBackCallback(4030 + BackDedupe.WINDOW_MS);
        check(noDup.fired == 2, "edge-swipe at WINDOW_MS fires normally when no trailing duplicate arrived, got " + noDup.fired);

        SimActivity gesture = new SimActivity();
        gesture.physicalDown(5000, 0);
        gesture.physicalUp(5030);
        gesture.gestureProgress();
        gesture.systemBackCallback(5080);
        check(gesture.fired == 2, "API 34+ onBackProgressed clears pending suppression immediately, got " + gesture.fired);

        // 8. Out-of-order / negative elapsed timestamps do not suppress.
        BackDedupe clock = new BackDedupe();
        clock.onPhysicalBack(6000, true);
        check(!clock.consumePhysicalBackDuplicate(5999), "timestamp earlier than last physical key is not suppressed");
        check(clock.consumePhysicalBackDuplicate(6005), "pending duplicate still available for valid timestamp");
        check(!clock.consumePhysicalBackDuplicate(6010), "already consumed after single suppression");

        // 9. Long Rewind hold (2000 ms hold -> release -> OnBackInvokedCallback 20 ms later): trailing system callback
        //    MUST be suppressed (both with repeats and without repeats), and a following edge-swipe still works.
        SimActivity rewindRepeats = new SimActivity();
        rewindRepeats.physicalDown(10000, 0);
        rewindRepeats.physicalDown(10500, 1);
        rewindRepeats.physicalDown(11000, 2);
        rewindRepeats.physicalDown(11500, 3);
        rewindRepeats.physicalUp(12000);
        rewindRepeats.systemBackCallback(12020);
        check(rewindRepeats.fired == 1, "2000 ms held BACK with repeats + trailing callback at +20 ms must be suppressed, got " + rewindRepeats.fired);
        rewindRepeats.systemBackCallback(12080);
        check(rewindRepeats.fired == 2, "edge-swipe after 2000 ms rewind hold must still fire, got " + rewindRepeats.fired);

        SimActivity rewindNoRepeats = new SimActivity();
        rewindNoRepeats.physicalDown(20000, 0);
        rewindNoRepeats.physicalUp(22000);
        rewindNoRepeats.systemBackCallback(22020);
        check(rewindNoRepeats.fired == 1, "2000 ms held BACK without repeats + trailing callback at +20 ms must be suppressed, got " + rewindNoRepeats.fired);
        rewindNoRepeats.systemBackCallback(22080);
        check(rewindNoRepeats.fired == 2, "edge-swipe after no-repeat 2000 ms hold must still fire, got " + rewindNoRepeats.fired);

        BackDedupe launcher = new BackDedupe();
        int depth = 3;
        for (long time : new long[]{30000, 30080, 30160}) {
            if (launcher.launcherKey(time, true, 0, false)) depth--;
            if (launcher.launcherKey(time + 15, true, 1, false)) depth--;
            if (launcher.launcherKey(time + 30, false, 0, false)) depth--;
            if (launcher.launcherCallback(time + 32)) depth--;
        }
        check(depth == 0, "three quick taps return exactly three levels");
        launcher.onGestureProgress();
        check(launcher.launcherCallback(30200), "a new gesture works immediately");
        check(!launcher.launcherKey(31000, true, 0, false), "a down is not a completed navigation");
        check(launcher.launcherCallback(32000), "system committed a held key before release");
        check(!launcher.launcherKey(32001, false, 0, false), "release cannot commit again");
        check(!launcher.launcherKey(33000, true, 0, false)
            && !launcher.launcherKey(33030, false, 0, true), "cancelled Back keeps the page");
        System.out.println("BackDedupeTest ok");
    }
}
