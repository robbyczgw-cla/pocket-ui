package xyz.pocketui.app;

/**
 * Suppresses at most one duplicate system back callback that Android 14+ ({@code OnBackInvokedDispatcher}) can fire
 * right after a physical {@code KEYCODE_BACK} key event was already handled in {@code dispatchKeyEvent}. Once that
 * single trailing duplicate is suppressed (or a touch edge-swipe progresses via {@link #onGestureProgress()}), the
 * pending latch is immediately consumed so a following intentional edge-swipe gesture is never swallowed. Pure Java,
 * tested on the JVM ({@code BackDedupeTest}).
 */
final class BackDedupe {
    static final long WINDOW_MS = 300;
    private boolean pending;
    private boolean down;

    /** Only an uncancelled release commits a launcher press. Android can invoke system Back
     * while the native queue is returning the key to the Activity, even on a long hold. */
    boolean launcherKey(long now, boolean pressed, int repeat, boolean cancelled) {
        if (pressed) {
            if (repeat == 0) down = true;
            return false;
        }
        boolean commit = down && !cancelled;
        down = false;
        if (commit) onPhysicalBack(now, true);
        return commit;
    }

    boolean launcherCallback(long now) {
        if (down) {
            down = false;
            return true;
        }
        return !consumePhysicalBackDuplicate(now);
    }
    private long lastPhysicalMs;

    /**
     * Records a physical {@code KEYCODE_BACK} key event at monotonic {@code uptimeMs}.
     * A fresh press ({@code freshPress == true}: {@code ACTION_DOWN} with {@code repeat == 0}) arms one pending
     * duplicate suppression. Repeats and {@code ACTION_UP} extend the window only while that pending duplicate has not
     * already been consumed.
     */
    synchronized void onPhysicalBack(long uptimeMs, boolean freshPress) {
        if (freshPress) {
            pending = true;
            lastPhysicalMs = uptimeMs;
        } else if (pending) {
            lastPhysicalMs = uptimeMs;
        }
    }

    /** Clears any pending physical-key suppression once an edge-swipe gesture visibly progresses (API 34+). */
    synchronized void onGestureProgress() {
        pending = false;
    }

    /**
     * Consumes and returns {@code true} for at most one trailing system back callback arriving within
     * {@link #WINDOW_MS} of a physical {@code KEYCODE_BACK} press. Immediately clears the pending latch when consumed
     * or expired so a directly following intentional edge-swipe gesture is never suppressed.
     */
    synchronized boolean consumePhysicalBackDuplicate(long uptimeMs) {
        if (!pending) return false;
        long elapsed = uptimeMs - lastPhysicalMs;
        if (elapsed >= 0 && elapsed < WINDOW_MS) {
            pending = false;
            return true;
        }
        if (elapsed >= WINDOW_MS) {
            pending = false;
        }
        return false;
    }
}
