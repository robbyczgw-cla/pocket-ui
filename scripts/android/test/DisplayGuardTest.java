package xyz.pocketui.app;

import java.util.concurrent.CountDownLatch;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * Pure display-placement and single-instance guards (`DisplayGuard`):
 * - Launching HandheldActivity on a secondary display moves once to Display.DEFAULT_DISPLAY when available.
 * - A Presentation is never opened on the Activity's own display.
 * - A `:handheld` process claims `NativeActivity` at most once and routes duplicate instances cleanly to `RestartView`.
 */
public final class DisplayGuardTest {
    private static void require(boolean value, String message) {
        if (!value) throw new AssertionError(message);
    }

    public static void main(String[] args) throws InterruptedException {
        // Retroid Pocket Duo: launched on lower display (id 2), Android 16 (API 36), default display 0 available.
        require(DisplayGuard.shouldMoveToDefault(36, 2, false, true, true), "launch on display 2 moves to display 0");
        require(DisplayGuard.shouldMoveToDefault(30, 1, false, true, true), "API 30+ secondary display moves");
        // Loop guard: once EXTRA_MOVED_TO_TOP is set, never relaunch again even if the OS placed us back on display 2.
        require(!DisplayGuard.shouldMoveToDefault(36, 2, true, true, true), "alreadyMoved blocks any relaunch loop");
        // Already on default display 0: stay put.
        require(!DisplayGuard.shouldMoveToDefault(36, 0, false, true, true), "default display stays put");
        // Unknown display id (-1), API < 30, unavailable/off default display, or blocked start: stay put.
        require(!DisplayGuard.shouldMoveToDefault(36, -1, false, true, true), "unknown own display stays put");
        require(!DisplayGuard.shouldMoveToDefault(29, 2, false, true, true), "API < 30 stays put");
        require(!DisplayGuard.shouldMoveToDefault(36, 2, false, false, true), "missing or off default display stays put");
        require(!DisplayGuard.shouldMoveToDefault(36, 2, false, true, false), "blocked launch stays put");

        // Hard invariant against self-covering Presentations (SecondDisplay and PlayerSecond).
        require(DisplayGuard.canPresentOn(0, 2), "activity on display 0 may open Presentation on display 2");
        require(!DisplayGuard.canPresentOn(2, 2), "activity on display 2 must NEVER open Presentation on display 2");
        require(!DisplayGuard.canPresentOn(0, 0), "activity on display 0 must NEVER open Presentation on display 0");
        require(!DisplayGuard.canPresentOn(0, -1), "negative target display is rejected");
        require(DisplayGuard.canPresentOn(-1, 2), "unknown own display still allows positive secondary display");

        // Duplicate-instance-per-process guard (for example CATEGORY_HOME arriving while :handheld already runs).
        require(!DisplayGuard.isDuplicateProcessInstance(false), "fresh :handheld process is not a duplicate");
        require(DisplayGuard.isDuplicateProcessInstance(true), "already-started :handheld process is a duplicate");
        AtomicBoolean started = new AtomicBoolean(false);
        require(DisplayGuard.tryClaimNativeStart(started), "first HandheldActivity claims native start");
        require(DisplayGuard.isDuplicateProcessInstance(started.get()), "latch records claimed native start");
        require(!DisplayGuard.tryClaimNativeStart(started), "second HandheldActivity in same process is rejected");
        require(!DisplayGuard.tryClaimNativeStart(started), "third HandheldActivity in same process is rejected");
        require(!DisplayGuard.tryClaimNativeStart(null), "null latch is rejected");

        // Concurrent claim race: exactly one thread may claim the process's native start.
        final AtomicBoolean race = new AtomicBoolean(false);
        final int threads = 8;
        final CountDownLatch ready = new CountDownLatch(threads);
        final CountDownLatch go = new CountDownLatch(1);
        final CountDownLatch done = new CountDownLatch(threads);
        final AtomicInteger winners = new AtomicInteger(0);
        for (int i = 0; i < threads; i++) {
            new Thread(() -> {
                ready.countDown();
                try { go.await(); } catch (InterruptedException ignored) {}
                if (DisplayGuard.tryClaimNativeStart(race)) winners.incrementAndGet();
                done.countDown();
            }).start();
        }
        ready.await();
        go.countDown();
        done.await();
        require(winners.get() == 1, "exactly one thread may claim native start, got " + winners.get());

        // Home launcher detection and RestartView Home relaunch routing.
        require(DisplayGuard.isHomeLaunch("android.intent.action.MAIN", true), "MAIN + CATEGORY_HOME is a Home launch");
        require(!DisplayGuard.isHomeLaunch("android.intent.action.MAIN", false), "MAIN without CATEGORY_HOME is not a Home launch");
        require(!DisplayGuard.isHomeLaunch("xyz.pocketui.app.CONTINUE", true), "non-MAIN action is not a Home launch");
        require(!DisplayGuard.isHomeLaunch(null, true), "null action is not a Home launch");
        require(DisplayGuard.shouldRelaunchAsHome(true, null), "active Home app without Continue relaunches as Home");
        require(DisplayGuard.shouldRelaunchAsHome(true, ""), "active Home app with empty Continue relaunches as Home");
        require(!DisplayGuard.shouldRelaunchAsHome(true, "/storage/emulated/0/ROMs/gba/x.gba"), "Continue launch must not be swallowed by Home relaunch");
        require(!DisplayGuard.shouldRelaunchAsHome(false, null), "non-Home app must never relaunch as Home");

        // Duplicate-launch handoff must end `:handheld` ONLY when RestartView actually started.
        require(DisplayGuard.shouldEndProcessAfterHandoff(true), "started RestartView handoff may end :handheld");
        require(!DisplayGuard.shouldEndProcessAfterHandoff(false), "failed RestartView start must NOT kill :handheld");

        // RestartView polling: launch only after old :handheld exits; abort instead of blind duplicate launch on timeout.
        require(DisplayGuard.decideRestartAction(false, 0, 10000) == DisplayGuard.RestartAction.LAUNCH, "exited immediately -> launch");
        require(DisplayGuard.decideRestartAction(false, 10000, 10000) == DisplayGuard.RestartAction.LAUNCH, "exited at timeout -> launch");
        require(DisplayGuard.decideRestartAction(false, 12000, 10000) == DisplayGuard.RestartAction.LAUNCH, "exited past timeout -> launch");
        require(DisplayGuard.decideRestartAction(true, 0, 10000) == DisplayGuard.RestartAction.WAIT, "still running at t=0 -> wait");
        require(DisplayGuard.decideRestartAction(true, 9999, 10000) == DisplayGuard.RestartAction.WAIT, "still running before timeout -> wait");
        require(DisplayGuard.decideRestartAction(true, 10000, 10000) == DisplayGuard.RestartAction.ABORT, "still running at timeout -> abort, never blind launch");
        require(DisplayGuard.decideRestartAction(true, 15000, 10000) == DisplayGuard.RestartAction.ABORT, "still running past timeout -> abort");

        // Bounded native flush runs off-thread and never hangs the UI thread past its budget.
        require(DisplayGuard.NATIVE_FLUSH_BUDGET_MS > 0 && DisplayGuard.NATIVE_FLUSH_BUDGET_MS <= 2000, "flush budget stays well below Android ANR limit");
        final AtomicBoolean ran = new AtomicBoolean(false);
        require(DisplayGuard.runBounded(() -> ran.set(true), 500, "test-fast"), "fast flush completes within budget");
        require(ran.get(), "fast flush ran");

        final CountDownLatch releaseStuck = new CountDownLatch(1);
        long t0 = System.nanoTime();
        boolean stuckDone = DisplayGuard.runBounded(() -> {
            try { releaseStuck.await(); } catch (InterruptedException ignored) {}
        }, 60, "test-stuck");
        long elapsedMs = (System.nanoTime() - t0) / 1_000_000L;
        releaseStuck.countDown();
        require(!stuckDone, "hung native flush must time out instead of blocking indefinitely");
        require(elapsedMs < 1000, "bounded wait returned promptly, took " + elapsedMs + " ms");

        require(DisplayGuard.runBounded(() -> { throw new RuntimeException("boom"); }, 500, "test-throw"), "throwing flush still completes latch");

        System.out.println("DisplayGuardTest ok");
    }
}
