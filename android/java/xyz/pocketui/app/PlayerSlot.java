package xyz.pocketui.app;

import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.function.BooleanSupplier;
import java.util.function.Consumer;

/**
 * Coordinates the single live {@link PlayerActivity} instance in the {@code :player} process.
 *
 * <p>Pressing Android Home can leave a paused {@link PlayerActivity} alive in a background task
 * while holding core memory and its per-game {@code flock} lock. When the shelf starts a new
 * {@link PlayerActivity}, {@link #activate(Handle)} tears down the previous instance synchronously
 * before the new surface and core start, so the replacement immediately acquires the game lock.
 */
final class PlayerSlot {
    interface Handle {
        /** Tears down this player session for replacement. Returns {@code true} only once it is no longer alive. */
        boolean teardownForReplacement();
    }

    private static Handle active;

    private PlayerSlot() {}

    /**
     * Installs {@code next} as the active player after tearing down any earlier instance first.
     *
     * <p>Returns {@code true} only when any previous instance has finished teardown and it is safe
     * for {@code next} to start its GL thread and call {@code nativeCreate}. If teardown times out
     * while the previous session is still alive, {@code next} is NOT installed, {@code onTimeout}
     * is invoked (so production can finish the Activity and reset the isolated {@code :player}
     * process), and {@code false} is returned.
     * Runs on the UI thread inside {@code PlayerActivity.onCreate}.
     */
    static boolean activate(Handle next, Runnable onTimeout) {
        Handle previous;
        synchronized (PlayerSlot.class) {
            previous = active;
        }
        if (previous != null && previous != next) {
            if (!previous.teardownForReplacement()) {
                if (onTimeout != null) {
                    onTimeout.run();
                }
                return false;
            }
        }
        synchronized (PlayerSlot.class) {
            if (active == previous || active == null) {
                active = next;
                return true;
            }
        }
        if (onTimeout != null) {
            onTimeout.run();
        }
        return false;
    }

    static boolean activate(Handle next) {
        return activate(next, null);
    }

    /** Clears the active slot only when {@code current} is still the installed instance. */
    static void release(Handle current) {
        synchronized (PlayerSlot.class) {
            if (active == current) {
                active = null;
            }
        }
    }

    /**
     * Releases {@code current} from the active slot only when teardown completed ({@code teardownStopped == true}).
     *
     * <p>If teardown timed out while the old core/GL thread is still alive ({@code teardownStopped == false}),
     * the slot stays occupied so a later {@link #activate} cannot treat the slot as empty and launch a concurrent
     * core in the same {@code :player} process. When {@code current} still owns the slot on timeout, {@code onTimeout}
     * runs so production can perform a controlled reset of the isolated {@code :player} process.
     *
     * @return {@code true} when the slot is safely released (or already belongs to another instance),
     *         {@code false} when teardown timed out while {@code current} still owns the slot.
     */
    static boolean releaseIfStopped(Handle current, boolean teardownStopped, Runnable onTimeout) {
        if (teardownStopped) {
            release(current);
            return true;
        }
        boolean stillActive;
        synchronized (PlayerSlot.class) {
            stillActive = (active == current);
        }
        if (stillActive) {
            if (onTimeout != null) {
                onTimeout.run();
            }
            return false;
        }
        return true;
    }

    /** Visible to JVM tests to inspect or reset the slot cleanly. */
    static synchronized Handle current() {
        return active;
    }

    static synchronized void resetForTest() {
        active = null;
    }

    /**
     * Queues {@code nativeStop} onto an old GL thread (which drains {@code queueEvent} even while
     * paused in AOSP {@code GLSurfaceView}) and waits up to {@code timeoutMs} for teardown to finish.
     * Exits early if {@code isAlive} flips false on its own (for example if the GL thread already
     * exited before draining the queue), preventing a deadlock or needless timeout stall.
     */
    static boolean awaitTeardown(
            BooleanSupplier isAlive,
            Consumer<Runnable> queueOnGlThread,
            Runnable nativeStop,
            long timeoutMs) {
        if (!isAlive.getAsBoolean()) {
            return true;
        }
        final CountDownLatch done = new CountDownLatch(1);
        queueOnGlThread.accept(() -> {
            try {
                nativeStop.run();
            } finally {
                done.countDown();
            }
        });
        long deadline = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(Math.max(0L, timeoutMs));
        while (true) {
            long remainingMs = TimeUnit.NANOSECONDS.toMillis(deadline - System.nanoTime());
            if (remainingMs <= 0L) {
                return !isAlive.getAsBoolean();
            }
            long stepMs = Math.min(50L, remainingMs);
            try {
                if (done.await(stepMs, TimeUnit.MILLISECONDS)) {
                    return true;
                }
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                return !isAlive.getAsBoolean();
            }
            if (!isAlive.getAsBoolean()) {
                return true;
            }
        }
    }
}
