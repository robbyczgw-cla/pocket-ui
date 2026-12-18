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
    /** Display.STATE_OFF (kept here so pure rules run on the host JVM without android.jar). */
    static final int DISPLAY_STATE_OFF = 1;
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

    /** A queued hide can arrive after the insert ends but before startActivity. The existing
     * lower window must cover that gap. Only the matching launch may expire its hold. */
    static final class DeckHandoff {
        private int target = -1;
        private long turn;

        long reserve(int display) {
            target = display;
            return ++turn;
        }

        boolean covers(int display) {
            return display >= 0 && target == display;
        }

        boolean expire(long ticket) {
            if (ticket != turn || target < 0) return false;
            reserve(-1);
            return true;
        }
    }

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

    /**
     * Whether a game Activity may be launched onto `targetDisplayId` using `ActivityOptions.setLaunchDisplayId`
     * (API 26+): requires a distinct, currently available display that Android permits, plus either our own
     * player (which adds `FLAG_ACTIVITY_NEW_TASK | FLAG_ACTIVITY_MULTIPLE_TASK`) or an external intent that
     * already starts a new task. Returning false falls back cleanly to the default display.
     */
    static boolean canLaunchGameOnDisplay(
        int sdkInt,
        int ownDisplayId,
        int targetDisplayId,
        boolean targetAvailable,
        boolean startAllowed,
        boolean newTaskOrOwnPlayer
    ) {
        if (sdkInt < 26) return false;
        if (targetDisplayId < 0) return false;
        if (ownDisplayId >= 0 && targetDisplayId == ownDisplayId) return false;
        return targetAvailable && startAllowed && newTaskOrOwnPlayer;
    }

    /**
     * Whether a target display is currently present and not `Display.STATE_OFF`.
     * Used both before launching onto a secondary display and when validating display inventory at player start.
     */
    static boolean isDisplayUsable(boolean present, int displayState) {
        return present && displayState != DISPLAY_STATE_OFF;
    }

    /**
     * Only mark `returnedToShelf` once at least one focus-handoff `startActivity` attempt actually succeeded.
     * Setting it prematurely before attempting to start would swallow a double failure.
     */
    static boolean shouldMarkReturnedToShelf(boolean primarySucceeded, boolean fallbackSucceeded) {
        return primarySucceeded || fallbackSucceeded;
    }

    /**
     * Starts a player in `:player`: `watch` hands the shelf this process's death watch first, then `takeOver` replaces
     * any earlier player in the process (which may block, time out and end the process). A process that dies while
     * taking over has already been watched, so the shelf hears of its end exactly once instead of waiting forever.
     * Returns `takeOver`'s result.
     */
    static boolean startPlayer(Runnable watch, java.util.function.BooleanSupplier takeOver) {
        if (watch != null) {
            try {
                watch.run();
            } catch (RuntimeException ignored) {
                // The start goes on: without the watch the shelf still hears the end or the process death later.
            }
        }
        return takeOver.getAsBoolean();
    }

    /**
     * The single way into `nativeCreate` for one `PlayerActivity`. Every exit closes it first; the GL thread enters only
     * while it is open, atomically with closing, so after {@link #close} no core creation can begin, and
     * {@link #settle} waits out one that already began before anything reports "no core" or "torn down".
     */
    static final class CoreGate {
        enum State {
            /** No core exists and none can be created any more. */
            NO_CORE,
            /** A core was created and has to be torn down. */
            CORE,
            /** A creation is still running after the wait: nothing may be confirmed yet. */
            BUSY,
        }

        private boolean closed;
        private boolean creating;
        private boolean created;

        /** GL thread, right before `nativeCreate`: false once any exit closed the gate. */
        synchronized boolean tryEnter() {
            if (closed) return false;
            creating = true;
            created = true;
            return true;
        }

        /** GL thread, once `nativeCreate` returned: `ok` false leaves no core behind. */
        synchronized void finished(boolean ok) {
            creating = false;
            if (!ok) created = false;
            notifyAll();
        }

        /** Any exit, before it reports: no core creation begins from now on. */
        synchronized void close() {
            closed = true;
        }

        /** The core this gate let in was torn down (a quit or a teardown confirmed it). */
        synchronized void tornDown() {
            created = false;
        }

        synchronized boolean isCreating() {
            return creating;
        }

        synchronized boolean isClosed() {
            return closed;
        }

        /** Closes the gate and waits at most `timeoutMs` for a creation that already began. */
        synchronized State settle(long timeoutMs) {
            closed = true;
            long deadline = System.nanoTime() + java.util.concurrent.TimeUnit.MILLISECONDS.toNanos(Math.max(0L, timeoutMs));
            while (creating) {
                long left = deadline - System.nanoTime();
                if (left <= 0L) return State.BUSY;
                try {
                    java.util.concurrent.TimeUnit.NANOSECONDS.timedWait(this, left);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                    return State.BUSY;
                }
            }
            return created ? State.CORE : State.NO_CORE;
        }
    }

    /** Bounded native teardown hook executed on the GL thread; returns true ONLY if `nativeTeardown()` returned cleanly. */
    interface TeardownRunner {
        boolean runBounded();
    }

    /**
     * Coordinates `PlayerActivity` exit teardown and shelf acknowledgement:
     * - `coreTornDown` is NEVER set before `nativeTeardown()` actually returns (or when no core was created).
     * - `MSG_PLAYER_ENDED` may be claimed at most once and ONLY after `coreTornDown` is confirmed.
     * - If teardown cannot be confirmed (GL paused, timeout, or exception), `shouldKillProcessOnExit()` instructs the
     *   caller to terminate `:player` so `linkToDeath` confirms process death instead of sending a premature end ack.
     */
    static final class PlayerExitGuard {
        private final AtomicBoolean coreTornDown = new AtomicBoolean(false);
        private final AtomicBoolean endedAcknowledged = new AtomicBoolean(false);
        private boolean returnedToShelf;

        /**
         * Confirms that no live core or save lock remains before allowing `MSG_PLAYER_ENDED`.
         * Returns true ONLY if the core was already torn down, never created, or `runner.runBounded()` returned true.
         */
        boolean confirmTeardown(boolean alreadyTornDown, boolean coreCreated, boolean glAvailable, TeardownRunner runner) {
            if (alreadyTornDown || !coreCreated) {
                coreTornDown.set(true);
                return true;
            }
            if (coreTornDown.get()) {
                return true;
            }
            if (!glAvailable || runner == null) {
                return false;
            }
            boolean ok;
            try {
                ok = runner.runBounded();
            } catch (Throwable ignored) {
                ok = false;
            }
            if (ok) {
                coreTornDown.set(true);
            }
            return ok;
        }

        boolean isCoreTornDown() {
            return coreTornDown.get();
        }

        /** Claims the single allowed `MSG_PLAYER_ENDED` acknowledgement ONLY once teardown is confirmed. */
        boolean tryClaimEndAck() {
            return coreTornDown.get() && endedAcknowledged.compareAndSet(false, true);
        }

        /** Whether exiting must kill `:player` so `linkToDeath` releases the session after confirmed process death. */
        boolean shouldKillProcessOnExit() {
            return !coreTornDown.get();
        }

        synchronized boolean needsShelfReturn() {
            return coreTornDown.get() && !returnedToShelf;
        }

        synchronized void recordShelfReturn(boolean primarySucceeded, boolean fallbackSucceeded) {
            if (shouldMarkReturnedToShelf(primarySucceeded, fallbackSucceeded)) {
                returnedToShelf = true;
            }
        }

        synchronized boolean isReturnedToShelf() {
            return returnedToShelf;
        }
    }

    /** Lifecycle phase of a secondary-display (`Play on: Lower screen`) player session. */
    enum SessionPhase {
        /** No secondary-display launch has started or a start was aborted before launch. */
        IDLE,
        /** `startActivity` was initiated on the secondary display; awaiting `MSG_PLAYER_STARTED`. */
        STARTING,
        /** `PlayerActivity` reported its concrete `taskId` and process Binder over the unexported channel. */
        RUNNING,
        /** Confirmed teardown (`MSG_PLAYER_ENDED`) or confirmed process death (`linkToDeath`) ended the session. */
        ENDED,
    }

    /** Result of querying `ActivityManager.getAppTasks()` for focus routing only (never session termination). */
    enum TaskQuery {
        /** ActivityManager confirmed the player task is present. */
        ALIVE,
        /** ActivityManager succeeded and did not list the player task. */
        MISSING,
        /** ActivityManager was unavailable or threw an exception (inconclusive). */
        FAILED,
    }

    /** Outcome of `HandheldActivity.onTopResumedActivityChanged(true)` for the active secondary-display session. */
    enum TopResumeDecision {
        /** No secondary-display player session is active: treat as normal shelf resume. */
        NOT_SECONDARY,
        /** Keep the shelf dark and wait for confirmed teardown or process death (never end early on task queries). */
        KEEP_DARK,
        /** The tracked secondary session's task is alive: refocus it and keep the shelf dark. */
        REFOCUS_PLAYER,
    }

    /** Immutable per-launch identity issued by `SecondarySession.begin` and sent over the app-internal channel. */
    static final class LaunchTicket {
        final long launchId;
        final String token;
        final int displayId;

        LaunchTicket(long launchId, String token, int displayId) {
            this.launchId = launchId;
            this.token = token;
            this.displayId = displayId;
        }
    }

    /**
     * Concrete session coordinator for `Play on: Lower screen` shared by `SecondDisplay` and `HandheldActivity`:
     * - Explicitly separates `STARTING`, `RUNNING`, and confirmed `ENDED` phases.
     * - Issues a unique monotonic `launchId` + unforgeable per-launch `token` for each secondary-display start.
     * - Locks the console deck until confirmed teardown (`onEnded`), confirmed process death (`onProcessDied`), or
     *   pre-start abort (`onLaunchAborted`) clears the concrete session.
     * - Uses `ActivityManager` task queries strictly for focus routing (`REFOCUS_PLAYER` vs `KEEP_DARK`), never as
     *   premature session termination on query failure or during `STARTING`.
     * - Ignores duplicate, stale, or foreign-token notifications idempotently.
     */
    static final class SecondarySession {
        private long nextLaunchId;
        private long activeLaunchId;
        private String activeToken;
        private int activeDisplayId = -1;
        private int activeTaskId = -1;
        private SessionPhase phase = SessionPhase.IDLE;
        private boolean deckLocked;
        private boolean displayRemoved;
        private boolean attached;

        private static boolean tokenEquals(String expected, String actual) {
            if (expected == null || actual == null || expected.isEmpty()) return false;
            if (expected.length() != actual.length()) return false;
            int diff = 0;
            for (int i = 0; i < expected.length(); i++) {
                diff |= expected.charAt(i) ^ actual.charAt(i);
            }
            return diff == 0;
        }

        /** Begins a new secondary-display launch on `displayId` (`STARTING`), locking the deck until confirmed end or abort. */
        synchronized LaunchTicket begin(int displayId, String token) {
            if (token == null || token.isEmpty()) throw new IllegalArgumentException("empty session token");
            long id = ++nextLaunchId;
            activeLaunchId = id;
            activeToken = token;
            activeDisplayId = displayId;
            activeTaskId = -1;
            phase = SessionPhase.STARTING;
            deckLocked = true;
            displayRemoved = false;
            attached = false;
            return new LaunchTicket(id, token, displayId);
        }

        /**
         * `PlayerActivity` of the active launch reached `:player` and hands over its process watch before it takes over
         * the process (`MSG_PLAYER_ATTACHED`): true when the shelf should watch that process from now on. The session
         * stays `STARTING`; a death from here on ends it (`onProcessDied`). Stale or foreign launches are ignored.
         */
        synchronized boolean onAttached(long launchId, String token) {
            if ((phase != SessionPhase.STARTING && phase != SessionPhase.RUNNING)
                || activeLaunchId == 0 || launchId != activeLaunchId || !tokenEquals(activeToken, token)) {
                return false;
            }
            attached = true;
            return true;
        }

        /** Records `PlayerActivity`'s concrete `taskId` and `displayId`, transitioning `STARTING -> RUNNING`. */
        synchronized boolean onStarted(long launchId, String token, int taskId, int displayId) {
            if ((phase != SessionPhase.STARTING && phase != SessionPhase.RUNNING)
                || activeLaunchId == 0 || launchId != activeLaunchId || !tokenEquals(activeToken, token)) {
                return false;
            }
            activeTaskId = taskId;
            if (displayId >= 0) activeDisplayId = displayId;
            phase = SessionPhase.RUNNING;
            attached = true;
            return true;
        }

        /**
         * Idempotently completes the active session after confirmed native core teardown (`MSG_PLAYER_ENDED`).
         * Transitions `STARTING`/`RUNNING` -> `ENDED` and releases the deck lock on the first matching call only.
         */
        synchronized boolean onEnded(long launchId, String token) {
            if ((phase != SessionPhase.STARTING && phase != SessionPhase.RUNNING)
                || activeLaunchId == 0 || launchId != activeLaunchId || !tokenEquals(activeToken, token)) {
                return false;
            }
            clearLocked(SessionPhase.ENDED);
            return true;
        }

        /**
         * Idempotently completes the active session after confirmed `:player` process death (`IBinder.DeathRecipient`).
         * Transitions `STARTING`/`RUNNING` -> `ENDED` and releases the deck lock.
         */
        synchronized boolean onProcessDied(long launchId, String token) {
            return onEnded(launchId, token);
        }

        /**
         * Aborts a secondary launch that never started (e.g. `startActivity` threw and fell back to top screen, or
         * `cancelLaunch` fired), releasing the deck lock ONLY while in `STARTING` for the matching `launchId`.
         */
        synchronized boolean onLaunchAborted(long launchId) {
            if (phase != SessionPhase.STARTING || activeLaunchId == 0 || launchId != activeLaunchId) {
                return false;
            }
            clearLocked(SessionPhase.IDLE);
            return true;
        }

        /**
         * Decides what `HandheldActivity` should do when display 0 becomes top-resumed:
         * - `IDLE` / `ENDED`: `NOT_SECONDARY` (normal shelf resume).
         * - `STARTING` / `RUNNING`: uses task queries ONLY for focus (`REFOCUS_PLAYER` when confirmed `ALIVE`,
         *   otherwise `KEEP_DARK`). Never ends a session on a missing or failed task query.
         */
        synchronized TopResumeDecision onTopResumed(TaskQuery concreteTask, TaskQuery anyPlayerTask) {
            if (phase != SessionPhase.STARTING && phase != SessionPhase.RUNNING) {
                return TopResumeDecision.NOT_SECONDARY;
            }
            if (phase == SessionPhase.STARTING) {
                return anyPlayerTask == TaskQuery.ALIVE ? TopResumeDecision.REFOCUS_PLAYER : TopResumeDecision.KEEP_DARK;
            }
            TaskQuery probe = activeTaskId >= 0 ? concreteTask : anyPlayerTask;
            return probe == TaskQuery.ALIVE ? TopResumeDecision.REFOCUS_PLAYER : TopResumeDecision.KEEP_DARK;
        }

        /**
         * Records whether `removedDisplayId` is the display hosting the active secondary session.
         * Keeps the deck locked until `PlayerActivity` confirms teardown (`onEnded`) or process death (`onProcessDied`).
         */
        synchronized boolean onDisplayRemoved(int removedDisplayId) {
            if ((phase == SessionPhase.STARTING || phase == SessionPhase.RUNNING) && activeDisplayId == removedDisplayId) {
                displayRemoved = true;
                return true;
            }
            return false;
        }

        synchronized SessionPhase phase() { return phase; }
        synchronized boolean isActive() { return phase == SessionPhase.STARTING || phase == SessionPhase.RUNNING; }
        synchronized boolean isDeckLocked() { return deckLocked; }
        synchronized boolean isStarted() { return phase == SessionPhase.RUNNING; }
        synchronized boolean isDisplayRemoved() { return displayRemoved; }
        synchronized boolean isAttached() { return attached; }
        synchronized long activeLaunchId() { return activeLaunchId; }
        synchronized String activeToken() { return activeToken; }
        synchronized int activeTaskId() { return activeTaskId; }
        synchronized int activeDisplayId() { return activeDisplayId; }

        private void clearLocked(SessionPhase nextPhase) {
            activeLaunchId = 0;
            activeToken = null;
            activeDisplayId = -1;
            activeTaskId = -1;
            phase = nextPhase;
            deckLocked = false;
            displayRemoved = false;
            attached = false;
        }
    }

    /**
     * Single-pointer filter for the lower Presentation surface (`SecondDisplay.Deck`): tracks the first finger's
     * pointer id across `ACTION_DOWN` -> `ACTION_MOVE` -> `ACTION_POINTER_UP` / `ACTION_UP` / `ACTION_CANCEL`.
     * When the primary finger lifts while another finger remains down, the gesture ends at the primary finger's
     * position and remaining fingers cannot take over a box drag or tap an unintended key until a fresh `ACTION_DOWN`.
     */
    static final class PrimaryTouch {
        static final int ACTION_DOWN = 0;
        static final int ACTION_UP = 1;
        static final int ACTION_MOVE = 2;
        static final int ACTION_CANCEL = 3;
        static final int ACTION_POINTER_DOWN = 5;
        static final int ACTION_POINTER_UP = 6;

        static final class Event {
            final int action;
            final int pointerId;
            final float x;
            final float y;

            Event(int action, int pointerId, float x, float y) {
                this.action = action;
                this.pointerId = pointerId;
                this.x = x;
                this.y = y;
            }
        }

        private int activePointerId = -1;

        int activePointerId() {
            return activePointerId;
        }

        void reset() {
            activePointerId = -1;
        }

        Event onDown(int pointerId, float x, float y) {
            activePointerId = pointerId;
            return new Event(ACTION_DOWN, pointerId, x, y);
        }

        Event onPointerDown(int pointerId, float x, float y) {
            return null;
        }

        Event onMove(int pointerId, float x, float y) {
            if (activePointerId < 0 || pointerId != activePointerId) return null;
            return new Event(ACTION_MOVE, pointerId, x, y);
        }

        Event onPointerUp(int pointerId, float x, float y) {
            if (activePointerId < 0 || pointerId != activePointerId) return null;
            activePointerId = -1;
            return new Event(ACTION_UP, pointerId, x, y);
        }

        Event onUp(int pointerId, float x, float y) {
            int expected = activePointerId;
            activePointerId = -1;
            if (expected < 0 || pointerId != expected) return null;
            return new Event(ACTION_UP, pointerId, x, y);
        }

        Event onCancel() {
            int expected = activePointerId;
            activePointerId = -1;
            if (expected < 0) return null;
            return new Event(ACTION_CANCEL, expected, 0f, 0f);
        }
    }
}
