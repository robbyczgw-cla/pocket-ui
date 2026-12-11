package xyz.pocketui.app;

import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Pure display-placement and single-instance guards shared by HandheldActivity, RestartView, SecondDisplay and PlayerSecond:
 * - Launching the shelf on a secondary display moves it once to Android's default display when available.
 * - A Presentation is never opened on the same display that hosts its own Activity.
 * - A `:handheld` process may enter `NativeActivity` (`winit::EventLoop`) at most once; any duplicate instance hands off
 *   to `RestartView` and ends the process cleanly instead of spinning up a second native thread.
 */
final class DisplayGuard {
    /** Display.DEFAULT_DISPLAY (kept here so pure rules run on the host JVM without android.jar). */
    static final int DEFAULT_DISPLAY = 0;
    /** Intent.ACTION_MAIN (kept here so pure rules run on the host JVM without android.jar). */
    static final String ACTION_MAIN = "android.intent.action.MAIN";
    /** Maximum time the UI thread waits for a background native flush before proceeding (avoids ANR). */
    static final long NATIVE_FLUSH_BUDGET_MS = 1500;

    enum RestartAction {
        /** Old `:handheld` process is still running within the wait window: poll again later. */
        WAIT,
        /** Old `:handheld` process has exited: safe to start a fresh HandheldActivity. */
        LAUNCH,
        /** Wait window elapsed while old `:handheld` is still running: abort rather than start a duplicate. */
        ABORT,
    }

    private DisplayGuard() {}

    /** Whether HandheldActivity should relaunch onto the default display before opening a Presentation. */
    static boolean shouldMoveToDefault(int sdkInt, int ownDisplayId, boolean alreadyMoved, boolean defaultAvailable, boolean startAllowed) {
        return sdkInt >= 30
            && ownDisplayId >= 0
            && ownDisplayId != DEFAULT_DISPLAY
            && !alreadyMoved
            && defaultAvailable
            && startAllowed;
    }

    /** Whether a Presentation may open on `targetDisplayId` for an Activity currently on `ownDisplayId`. */
    static boolean canPresentOn(int ownDisplayId, int targetDisplayId) {
        if (targetDisplayId < 0) return false;
        if (ownDisplayId >= 0 && ownDisplayId == targetDisplayId) return false;
        return true;
    }

    /** Whether a second HandheldActivity entered an already-started `:handheld` process. */
    static boolean isDuplicateProcessInstance(boolean nativeStarted) {
        return nativeStarted;
    }

    /**
     * Claims the process's single allowed `NativeActivity` start.
     * Returns true only for the first caller; every subsequent caller gets false and must
     * restart via `RestartView` without calling `super.onCreate`.
     */
    static boolean tryClaimNativeStart(AtomicBoolean nativeStarted) {
        return nativeStarted != null && nativeStarted.compareAndSet(false, true);
    }

    /** Only end `:handheld` after `RestartView` actually started; never kill the live view on a failed handoff. */
    static boolean shouldEndProcessAfterHandoff(boolean handoffStarted) {
        return handoffStarted;
    }

    /**
     * Decides what `RestartView` should do on each poll tick:
     * - Once `:handheld` is gone, `LAUNCH` a fresh instance.
     * - While `:handheld` is still alive within `maxWaitMs`, `WAIT`.
     * - If `:handheld` is still alive at or past `maxWaitMs`, `ABORT` cleanly instead of starting a second instance.
     */
    static RestartAction decideRestartAction(boolean oldProcessRunning, long waitedMs, long maxWaitMs) {
        if (!oldProcessRunning) return RestartAction.LAUNCH;
        if (waitedMs < maxWaitMs) return RestartAction.WAIT;
        return RestartAction.ABORT;
    }

    /**
     * Runs `task` on a short daemon background thread and waits at most `budgetMs` for completion.
     * Returns true if `task` finished within the budget, false if it timed out or the caller was interrupted.
     */
    static boolean runBounded(Runnable task, long budgetMs, String threadName) {
        if (task == null) return true;
        java.util.concurrent.CountDownLatch done = new java.util.concurrent.CountDownLatch(1);
        Thread worker = new Thread(() -> {
            try {
                task.run();
            } catch (Throwable ignored) {
                // Callers log their own failures; never leave the latch waiting.
            } finally {
                done.countDown();
            }
        }, threadName == null ? "pocket-bounded" : threadName);
        worker.setDaemon(true);
        worker.start();
        if (budgetMs <= 0) return done.getCount() == 0;
        try {
            return done.await(budgetMs, java.util.concurrent.TimeUnit.MILLISECONDS);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            return false;
        }
    }

    /** Whether an incoming intent is a Home launcher start (`ACTION_MAIN` with `CATEGORY_HOME`). */
    static boolean isHomeLaunch(String action, boolean hasHomeCategory) {
        return ACTION_MAIN.equals(action) && hasHomeCategory;
    }

    /**
     * Whether `RestartView` should relaunch via the Home intent so `HandheldActivity` runs inside
     * Android's Home task (avoiding duplicate task creation on subsequent Home presses).
     * Never used when a specific Continue game was requested or when this app does not hold the Home role.
     */
    static boolean shouldRelaunchAsHome(boolean holdsHomeRole, String continuePath) {
        return holdsHomeRole && (continuePath == null || continuePath.isEmpty());
    }
}
