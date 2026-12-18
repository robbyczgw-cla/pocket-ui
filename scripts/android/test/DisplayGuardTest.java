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
        DisplayGuard.DeckHandoff deck = new DisplayGuard.DeckHandoff();
        require(!deck.covers(2), "ordinary hide must dismiss");
        long insert = deck.reserve(2);
        require(deck.covers(2) && !deck.covers(3), "hide before startActivity must keep the correct panel covered");
        long player = deck.reserve(2);
        require(!deck.expire(insert) && deck.covers(2), "late timeout cannot expose the launcher");
        deck.reserve(-1);
        require(!deck.covers(2) && !deck.expire(player), "stop, abort or external launch releases the panel");
        require(deck.expire(deck.reserve(2)) && !deck.covers(2), "failed takeover releases the panel");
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

        // Secondary-display game launch (`Play on: Lower screen`) and fallback rules.
        require(DisplayGuard.canLaunchGameOnDisplay(36, 0, 2, true, true, true), "Duo: display 0 -> display 2 allowed for own player / NEW_TASK");
        require(DisplayGuard.canLaunchGameOnDisplay(26, 0, 1, true, true, true), "API 26+ supports setLaunchDisplayId");
        require(!DisplayGuard.canLaunchGameOnDisplay(25, 0, 1, true, true, true), "API < 26 cannot use setLaunchDisplayId");
        require(!DisplayGuard.canLaunchGameOnDisplay(36, 0, -1, true, true, true), "negative target display falls back");
        require(!DisplayGuard.canLaunchGameOnDisplay(36, 2, 2, true, true, true), "launching onto own display falls back");
        require(!DisplayGuard.canLaunchGameOnDisplay(36, 0, 2, false, true, true), "unplugged/missing display 2 falls back to display 0");
        require(!DisplayGuard.canLaunchGameOnDisplay(36, 0, 2, true, false, true), "Android refusing display 2 falls back to display 0");
        require(!DisplayGuard.canLaunchGameOnDisplay(36, 0, 2, true, true, false), "external intent without NEW_TASK cannot move display");

        // Display inventory validation at player start and pre-launch (`isDisplayUsable`).
        require(DisplayGuard.isDisplayUsable(true, 2), "present ON display is usable");
        require(DisplayGuard.isDisplayUsable(true, 3), "present DOZE display is still listed as non-OFF");
        require(!DisplayGuard.isDisplayUsable(true, DisplayGuard.DISPLAY_STATE_OFF), "present STATE_OFF display is rejected");
        require(!DisplayGuard.isDisplayUsable(false, 2), "missing display is rejected");

        // PlayerExitGuard: `coreTornDown` MUST NOT be set before nativeTeardown actually returns, and `MSG_PLAYER_ENDED`
        // MUST NOT be sent on paused GL, timeout, or exception (fall back to process kill + linkToDeath instead).
        DisplayGuard.PlayerExitGuard pausedExit = new DisplayGuard.PlayerExitGuard();
        require(!pausedExit.confirmTeardown(false, true, false, () -> true), "paused GL must not confirm teardown");
        require(!pausedExit.isCoreTornDown(), "coreTornDown stays false when GL is paused");
        require(!pausedExit.tryClaimEndAck(), "MSG_PLAYER_ENDED blocked while teardown unconfirmed");
        require(pausedExit.shouldKillProcessOnExit(), "unconfirmed teardown requires process kill for linkToDeath");
        require(!pausedExit.needsShelfReturn(), "no premature shelf return while core still alive");

        DisplayGuard.PlayerExitGuard timeoutExit = new DisplayGuard.PlayerExitGuard();
        require(!timeoutExit.confirmTeardown(false, true, true, () -> false), "timed-out teardown must return false");
        require(!timeoutExit.isCoreTornDown(), "coreTornDown stays false after teardown timeout");
        require(!timeoutExit.tryClaimEndAck(), "MSG_PLAYER_ENDED blocked after teardown timeout");
        require(timeoutExit.shouldKillProcessOnExit(), "timed-out teardown requires process kill");

        DisplayGuard.PlayerExitGuard throwExit = new DisplayGuard.PlayerExitGuard();
        require(!throwExit.confirmTeardown(false, true, true, () -> { throw new RuntimeException("teardown boom"); }), "throwing teardown returns false");
        require(!throwExit.isCoreTornDown(), "coreTornDown stays false when nativeTeardown throws");
        require(!throwExit.tryClaimEndAck(), "MSG_PLAYER_ENDED blocked after teardown exception");
        // If GL later runs teardown cleanly, it can still confirm and send the single ack.
        require(throwExit.confirmTeardown(false, true, true, () -> true), "retry succeeds once nativeTeardown returns");
        require(throwExit.isCoreTornDown(), "coreTornDown set only after confirmed nativeTeardown");
        require(!throwExit.shouldKillProcessOnExit(), "confirmed teardown does not need process kill");
        require(throwExit.tryClaimEndAck(), "MSG_PLAYER_ENDED claimed once after confirmed teardown");
        require(!throwExit.tryClaimEndAck(), "duplicate MSG_PLAYER_ENDED suppressed");
        // Shelf return retry after double failure does not resend MSG_PLAYER_ENDED.
        require(throwExit.needsShelfReturn(), "confirmed teardown still needs shelf focus return");
        throwExit.recordShelfReturn(false, false);
        require(throwExit.needsShelfReturn(), "double shelf-return failure keeps retry open");
        require(!throwExit.tryClaimEndAck(), "retry still does not resend MSG_PLAYER_ENDED");
        throwExit.recordShelfReturn(false, true);
        require(!throwExit.needsShelfReturn() && throwExit.isReturnedToShelf(), "successful fallback completes shelf return");

        // Display unavailable at start before nativeCreate: no core exists, so immediate teardown confirmation is valid.
        DisplayGuard.PlayerExitGuard preCreateExit = new DisplayGuard.PlayerExitGuard();
        require(preCreateExit.confirmTeardown(false, false, false, null), "uncreated core confirms teardown immediately");
        require(preCreateExit.tryClaimEndAck(), "uncreated core sends single MSG_PLAYER_ENDED");

        // Production secondary-display session state machine (`DisplayGuard.SecondarySession`):
        // separates IDLE / STARTING / RUNNING / ENDED; task queries only route focus (never end session early).
        DisplayGuard.SecondarySession session = new DisplayGuard.SecondarySession();
        require(session.phase() == DisplayGuard.SessionPhase.IDLE && !session.isActive() && !session.isDeckLocked(), "fresh session is IDLE and deck unlocked");
        require(session.onTopResumed(DisplayGuard.TaskQuery.ALIVE, DisplayGuard.TaskQuery.ALIVE) == DisplayGuard.TopResumeDecision.NOT_SECONDARY, "idle top-resume is NOT_SECONDARY");
        require(!session.onEnded(1, "tok-1"), "end on idle session is ignored");

        DisplayGuard.LaunchTicket t1 = session.begin(2, "tok-1");
        require(t1.launchId == 1 && "tok-1".equals(t1.token) && t1.displayId == 2, "ticket 1 captures launchId/token/display");
        require(session.phase() == DisplayGuard.SessionPhase.STARTING && session.isActive() && session.isDeckLocked() && !session.isStarted(), "begin enters STARTING and locks deck");
        require(session.activeTaskId() == -1, "taskId unknown until PlayerActivity reports start");

        // Wrong token or wrong launchId cannot bind or end session 1.
        require(!session.onStarted(1, "wrong", 42, 2), "wrong token rejected on start");
        require(!session.onStarted(99, "tok-1", 42, 2), "wrong launchId rejected on start");
        require(!session.onEnded(1, "wrong"), "wrong token rejected on end");
        require(!session.onEnded(99, "tok-1"), "wrong launchId rejected on end");
        require(session.phase() == DisplayGuard.SessionPhase.STARTING && session.isDeckLocked(), "rejected calls keep STARTING and deck lock intact");

        // Startup phase BEFORE MSG_PLAYER_STARTED: missing or failed task query MUST keep shelf dark (NEVER SESSION_GONE!).
        require(session.onTopResumed(DisplayGuard.TaskQuery.MISSING, DisplayGuard.TaskQuery.ALIVE) == DisplayGuard.TopResumeDecision.REFOCUS_PLAYER, "STARTING with visible player task refocuses player");
        require(session.onTopResumed(DisplayGuard.TaskQuery.MISSING, DisplayGuard.TaskQuery.MISSING) == DisplayGuard.TopResumeDecision.KEEP_DARK, "STARTING before task appears stays dark");
        require(session.onTopResumed(DisplayGuard.TaskQuery.FAILED, DisplayGuard.TaskQuery.FAILED) == DisplayGuard.TopResumeDecision.KEEP_DARK, "STARTING with failed query stays dark");
        require(session.phase() == DisplayGuard.SessionPhase.STARTING && session.isDeckLocked(), "top-resume queries never end STARTING session");

        // PlayerActivity reports concrete taskId=42 over unexported channel -> transitions STARTING -> RUNNING.
        require(session.onStarted(1, "tok-1", 42, 2), "valid start binds concrete taskId");
        require(session.phase() == DisplayGuard.SessionPhase.RUNNING && session.isStarted() && session.activeTaskId() == 42, "RUNNING phase and concrete taskId recorded");
        require(!session.onLaunchAborted(1), "cannot abort an already RUNNING session");
        require(session.onTopResumed(DisplayGuard.TaskQuery.ALIVE, DisplayGuard.TaskQuery.ALIVE) == DisplayGuard.TopResumeDecision.REFOCUS_PLAYER, "alive concrete task refocuses player");
        require(session.onTopResumed(DisplayGuard.TaskQuery.MISSING, DisplayGuard.TaskQuery.ALIVE) == DisplayGuard.TopResumeDecision.KEEP_DARK, "missing concrete task keeps dark until confirmed end or linkToDeath");
        require(session.onTopResumed(DisplayGuard.TaskQuery.FAILED, DisplayGuard.TaskQuery.FAILED) == DisplayGuard.TopResumeDecision.KEEP_DARK, "failed task query during sleep/wake keeps dark");
        require(session.phase() == DisplayGuard.SessionPhase.RUNNING && session.isDeckLocked(), "failed/missing task queries never prematurely end RUNNING session");

        // Display removal reports match for display 2, ignores display 3, and keeps deck locked until teardown or process death confirms end.
        require(!session.onDisplayRemoved(3), "unrelated display removal ignored");
        require(session.onDisplayRemoved(2) && session.isDisplayRemoved(), "active display removal detected");
        require(session.isDeckLocked(), "deck stays locked until confirmed session end");

        // Confirmed end clears session -> ENDED and unlocks deck; duplicate end is idempotently ignored.
        require(session.onEnded(1, "tok-1"), "confirmed end transitions active session");
        require(session.phase() == DisplayGuard.SessionPhase.ENDED && !session.isActive() && !session.isDeckLocked() && session.activeTaskId() == -1, "end enters ENDED and unlocks deck");
        require(!session.onEnded(1, "tok-1"), "duplicate end is ignored");
        require(session.onTopResumed(DisplayGuard.TaskQuery.MISSING, DisplayGuard.TaskQuery.MISSING) == DisplayGuard.TopResumeDecision.NOT_SECONDARY, "ENDED top-resume returns NOT_SECONDARY");

        // Launch 2 starts; a stale end from launch 1 MUST NOT affect launch 2; confirmed process death ends launch 2 cleanly.
        DisplayGuard.LaunchTicket t2 = session.begin(2, "tok-2");
        require(t2.launchId == 2 && session.phase() == DisplayGuard.SessionPhase.STARTING, "launchId increments monotonically");
        require(!session.onEnded(1, "tok-1"), "stale launch 1 end must not kill launch 2");
        require(session.onStarted(2, "tok-2", 77, 2) && session.phase() == DisplayGuard.SessionPhase.RUNNING, "launch 2 enters RUNNING");
        require(!session.onProcessDied(2, "wrong"), "wrong token cannot end via process death");
        require(session.onProcessDied(2, "tok-2"), "confirmed linkToDeath ends RUNNING session");
        require(session.phase() == DisplayGuard.SessionPhase.ENDED && !session.isActive() && !session.isDeckLocked(), "process death unlocks deck and enters ENDED");
        require(!session.onEnded(2, "tok-2"), "late MSG_PLAYER_ENDED after linkToDeath is idempotently ignored");

        // Launch 3 hot-unplug BEFORE start: display removed in STARTING, then PlayerActivity validates display on start and sends MSG_PLAYER_ENDED.
        DisplayGuard.LaunchTicket t3 = session.begin(2, "tok-3");
        require(session.onDisplayRemoved(2) && session.isDisplayRemoved() && session.isDeckLocked(), "hot-unplug in STARTING keeps deck locked");
        require(session.onEnded(t3.launchId, t3.token), "PlayerActivity display validation ends STARTING session cleanly");
        require(session.phase() == DisplayGuard.SessionPhase.ENDED && !session.isDeckLocked(), "pre-start hot-unplug cleanly unlocks deck");

        // Launch 4 fallback abort releases deck lock for matching launchId in STARTING only.
        DisplayGuard.LaunchTicket t4 = session.begin(2, "tok-4");
        require(!session.onLaunchAborted(1), "stale abort ignored");
        require(session.onLaunchAborted(t4.launchId), "matching launch abort clears STARTING session and unlocks deck");
        require(session.phase() == DisplayGuard.SessionPhase.IDLE && !session.isActive() && !session.isDeckLocked(), "aborted session returns to IDLE and unlocks deck");

        // `returnedToShelf` is set ONLY when a return-to-shelf start attempt actually succeeded.
        require(DisplayGuard.shouldMarkReturnedToShelf(true, false), "primary return success marks returnedToShelf");
        require(DisplayGuard.shouldMarkReturnedToShelf(false, true), "fallback return success marks returnedToShelf");
        require(!DisplayGuard.shouldMarkReturnedToShelf(false, false), "double failure must NOT mark returnedToShelf");

        earlyPlayerDeathEndsTheSessionOnce();
        displayLossNeverConfirmsBeforeACoreThatIsBeingCreated();
        primaryTouchTracksActivePointerAcrossMultiTouch();

        System.out.println("DisplayGuardTest ok");
    }

    /** A player that dies while it takes `:player` over (before `MSG_PLAYER_STARTED`): the shelf already watches it. */
    private static void earlyPlayerDeathEndsTheSessionOnce() {
        DisplayGuard.SecondarySession session = new DisplayGuard.SecondarySession();
        DisplayGuard.LaunchTicket previous = session.begin(2, "tok-old");
        require(session.onStarted(previous.launchId, previous.token, 10, 2), "the earlier game runs");
        require(session.onEnded(previous.launchId, previous.token), "and ended");
        DisplayGuard.LaunchTicket t = session.begin(2, "tok-new");
        final java.util.List<String> order = new java.util.ArrayList<>();
        final boolean[] watched = {false};
        // The process watch goes out first; the takeover blocks on the stuck predecessor and ends the process.
        boolean took = DisplayGuard.startPlayer(
            () -> { order.add("watch"); watched[0] = session.onAttached(t.launchId, t.token); },
            () -> { order.add("takeover"); return false; });
        require(!took, "the takeover failed");
        require(order.equals(java.util.Arrays.asList("watch", "takeover")), "the watch must precede the takeover, got " + order);
        require(watched[0] && session.isAttached(), "the shelf watches the new process before its first confirmation");
        require(session.phase() == DisplayGuard.SessionPhase.STARTING, "still starting: no task or display confirmed yet");
        // The death notice of the watched process resolves the start exactly once and unlocks the deck.
        require(session.onProcessDied(t.launchId, t.token), "death before MSG_PLAYER_STARTED ends the session");
        require(!session.isDeckLocked() && !session.isActive(), "the shelf is usable again");
        require(!session.onProcessDied(t.launchId, t.token), "a second death notice is ignored");
        // Late messages of the earlier game or of the dead launch change nothing.
        require(!session.onEnded(previous.launchId, previous.token), "a late end of the predecessor is ignored");
        require(!session.onAttached(previous.launchId, previous.token), "a late attach of the predecessor is ignored");
        require(!session.onStarted(t.launchId, t.token, 11, 2), "a start of the dead launch is ignored");
        // A failing watch never blocks the start itself.
        require(DisplayGuard.startPlayer(() -> { throw new IllegalStateException("no channel"); }, () -> true), "the start goes on");
    }

    /** Display loss while the GL thread is about to create or is creating the core (`PlayerActivity`). */
    private static void displayLossNeverConfirmsBeforeACoreThatIsBeingCreated() throws InterruptedException {
        // The exit closed the gate before the GL thread got there: no core is ever created.
        DisplayGuard.CoreGate early = new DisplayGuard.CoreGate();
        require(early.settle(0) == DisplayGuard.CoreGate.State.NO_CORE, "nothing created: no core");
        require(!early.tryEnter(), "after an exit no core creation begins");

        // The GL thread is inside nativeCreate when the display goes: the exit waits for it and then sees the core.
        final DisplayGuard.CoreGate gate = new DisplayGuard.CoreGate();
        require(gate.tryEnter(), "the GL thread enters");
        final CountDownLatch release = new CountDownLatch(1);
        Thread gl = new Thread(() -> {
            try { release.await(); } catch (InterruptedException ignored) {}
            gate.finished(true);
        });
        gl.setDaemon(true); // a failed check never leaves the JVM waiting for it
        gl.start();
        require(gate.settle(50) == DisplayGuard.CoreGate.State.BUSY, "a creation in progress is never confirmed as no core");
        require(!gate.tryEnter(), "and no second creation begins");
        release.countDown();
        require(gate.settle(5000) == DisplayGuard.CoreGate.State.CORE, "once created, the core has to be torn down first");
        gl.join();
        gate.tornDown();
        require(gate.settle(0) == DisplayGuard.CoreGate.State.NO_CORE, "torn down: no core left");

        // A creation that failed leaves nothing behind.
        DisplayGuard.CoreGate failed = new DisplayGuard.CoreGate();
        require(failed.tryEnter(), "enters");
        failed.finished(false);
        require(failed.settle(0) == DisplayGuard.CoreGate.State.NO_CORE, "a failed creation leaves no core");

        // The end acknowledgement follows the gate: confirmed for no core, withheld while a core exists without teardown.
        DisplayGuard.PlayerExitGuard noCore = new DisplayGuard.PlayerExitGuard();
        require(noCore.confirmTeardown(false, false, false, null) && noCore.tryClaimEndAck(), "no core: the end may be acknowledged");
        DisplayGuard.PlayerExitGuard withCore = new DisplayGuard.PlayerExitGuard();
        require(!withCore.confirmTeardown(false, true, false, null) && !withCore.tryClaimEndAck(), "a core without confirmed teardown withholds the end");
    }

    /** Multi-touch on the lower Presentation: lifting finger 1 never lets finger 2 hijack a drag or tap a key. */
    private static void primaryTouchTracksActivePointerAcrossMultiTouch() {
        DisplayGuard.PrimaryTouch touch = new DisplayGuard.PrimaryTouch();
        require(touch.activePointerId() == -1, "starts idle");

        // Finger 0 goes down and drags; finger 1 touches down alongside it and is ignored.
        DisplayGuard.PrimaryTouch.Event down = touch.onDown(10, 0.2f, 0.5f);
        require(down != null && down.action == DisplayGuard.PrimaryTouch.ACTION_DOWN && down.pointerId == 10, "primary down");
        require(touch.onPointerDown(11, 0.8f, 0.5f) == null, "second finger down is ignored");
        require(touch.activePointerId() == 10, "primary stays finger 10");

        // Moves for finger 11 are ignored; moves for finger 10 continue cleanly.
        require(touch.onMove(11, 0.85f, 0.5f) == null, "second finger move is ignored");
        DisplayGuard.PrimaryTouch.Event move = touch.onMove(10, 0.35f, 0.5f);
        require(move != null && move.action == DisplayGuard.PrimaryTouch.ACTION_MOVE && move.x == 0.35f, "primary move passes");

        // Finger 10 lifts via ACTION_POINTER_UP while finger 11 stays down: emits UP at finger 10 and clears active pointer.
        DisplayGuard.PrimaryTouch.Event lift = touch.onPointerUp(10, 0.35f, 0.5f);
        require(lift != null && lift.action == DisplayGuard.PrimaryTouch.ACTION_UP && lift.pointerId == 10 && lift.x == 0.35f, "primary pointer up ends gesture");
        require(touch.activePointerId() == -1, "no active pointer remains after primary lifts");

        // Finger 11 moving and lifting afterwards MUST emit nothing (no drag takeover, no unintended key tap).
        require(touch.onMove(11, 0.9f, 0.5f) == null, "remaining finger move cannot hijack drag");
        require(touch.onUp(11, 0.9f, 0.5f) == null, "remaining finger up cannot tap a key");

        // Next gesture with finger 20 down, finger 21 down, then finger 21 lifts first: finger 20 keeps control.
        require(touch.onDown(20, 0.4f, 0.6f) != null, "fresh gesture starts cleanly");
        require(touch.onPointerDown(21, 0.7f, 0.6f) == null, "second finger ignored");
        require(touch.onPointerUp(21, 0.7f, 0.6f) == null, "lifting non-primary finger ignored");
        require(touch.activePointerId() == 20, "primary keeps control");
        DisplayGuard.PrimaryTouch.Event m20 = touch.onMove(20, 0.5f, 0.6f);
        require(m20 != null && m20.action == DisplayGuard.PrimaryTouch.ACTION_MOVE, "primary still moves");
        DisplayGuard.PrimaryTouch.Event u20 = touch.onUp(20, 0.5f, 0.6f);
        require(u20 != null && u20.action == DisplayGuard.PrimaryTouch.ACTION_UP && u20.pointerId == 20, "primary up finishes");

        // Surface loss (`reset`) and ACTION_CANCEL clear active state and drop stray subsequent events.
        require(touch.onDown(30, 0.1f, 0.1f) != null, "down before cancel");
        DisplayGuard.PrimaryTouch.Event cancel = touch.onCancel();
        require(cancel != null && cancel.action == DisplayGuard.PrimaryTouch.ACTION_CANCEL, "cancel emitted once");
        require(touch.onCancel() == null && touch.onUp(30, 0.1f, 0.1f) == null, "post-cancel events ignored");
        require(touch.onDown(31, 0.1f, 0.1f) != null, "down before surface loss");
        touch.reset();
        require(touch.activePointerId() == -1 && touch.onMove(31, 0.2f, 0.2f) == null && touch.onUp(31, 0.2f, 0.2f) == null, "reset drops stray events after surface loss");
    }
}
