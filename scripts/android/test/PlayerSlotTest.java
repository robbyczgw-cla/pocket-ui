package xyz.pocketui.app;

import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;

/**
 * Single-active-player lifecycle and bounded GL-thread teardown ({@link PlayerSlot}).
 * Runs on the JVM via {@code scripts/android/test/java-reader-rule.sh}.
 */
public final class PlayerSlotTest {
    private static void require(boolean condition, String message) {
        if (!condition) {
            throw new AssertionError(message);
        }
    }

    /** Minimal simulation of AOSP GLSurfaceView.GLThread while paused: drains queued events even when parked. */
    private static final class ParkedGlThread {
        private final Object lock = new Object();
        private final ArrayDeque<Runnable> queue = new ArrayDeque<>();
        private boolean stopLoop;
        private final Thread thread;

        ParkedGlThread(String name) {
            thread = new Thread(() -> {
                while (true) {
                    Runnable job;
                    synchronized (lock) {
                        while (queue.isEmpty() && !stopLoop) {
                            try {
                                lock.wait();
                            } catch (InterruptedException e) {
                                return;
                            }
                        }
                        if (queue.isEmpty() && stopLoop) {
                            return;
                        }
                        job = queue.removeFirst();
                    }
                    job.run();
                }
            }, name);
            thread.setDaemon(true);
            thread.start();
        }

        void queueEvent(Runnable r) {
            synchronized (lock) {
                queue.addLast(r);
                lock.notifyAll();
            }
        }

        void shutdown() throws InterruptedException {
            synchronized (lock) {
                stopLoop = true;
                lock.notifyAll();
            }
            thread.join(1000L);
        }
    }

    public static void main(String[] args) throws Exception {
        PlayerSlot.resetForTest();

        // 1. Activating a replacement tears down the background player synchronously before returning,
        //    and a late onDestroy release from the old instance never clears the replacement.
        List<String> events = new ArrayList<>();
        PlayerSlot.Handle first = () -> {
            events.add("teardown-first");
            return true;
        };
        PlayerSlot.Handle second = () -> {
            events.add("teardown-second");
            return true;
        };

        require(PlayerSlot.activate(first), "first player activation succeeds");
        require(PlayerSlot.current() == first, "first player installed");
        require(events.isEmpty(), "first activation tears down nothing");

        require(PlayerSlot.activate(second), "second player activation succeeds");
        require(PlayerSlot.current() == second, "second player replaces first");
        require(events.size() == 1 && "teardown-first".equals(events.get(0)),
                "activating second must tear down first synchronously: " + events);

        PlayerSlot.release(first);
        require(PlayerSlot.current() == second, "late release of old activity must keep replacement active");

        PlayerSlot.release(second);
        require(PlayerSlot.current() == null, "releasing current activity clears slot");

        // 2. End-to-end replacement of a parked GL thread holding an exclusive game lock:
        //    before replacement the same game key is blocked; after PlayerSlot.activate(second),
        //    the parked GL thread drains nativeStop, releases the lock, and second acquires it immediately.
        AtomicReference<String> gameLockOwner = new AtomicReference<>(null);
        AtomicBoolean firstAlive = new AtomicBoolean(false);
        ParkedGlThread oldGl = new ParkedGlThread("test-old-gl");
        CountDownLatch firstLocked = new CountDownLatch(1);
        oldGl.queueEvent(() -> {
            require(gameLockOwner.compareAndSet(null, "first"), "first GL thread claims game lock");
            firstAlive.set(true);
            firstLocked.countDown();
        });
        require(firstLocked.await(1000L, TimeUnit.MILLISECONDS), "first GL thread acquired lock");

        // Reproduce the pre-fix bug condition: without replacement teardown, the lock is still held.
        require(!gameLockOwner.compareAndSet(null, "second"), "lock must be held while first player is parked");

        PlayerSlot.Handle bgPlayer = () -> {
            boolean stopped = PlayerSlot.awaitTeardown(
                    firstAlive::get,
                    oldGl::queueEvent,
                    () -> {
                        gameLockOwner.compareAndSet("first", null);
                        firstAlive.set(false);
                    },
                    2000L);
            require(stopped, "parked GL thread must tear down well within timeout");
            return stopped;
        };
        PlayerSlot.Handle fgPlayer = () -> true;

        require(PlayerSlot.activate(bgPlayer), "bgPlayer activates cleanly");
        long startNs = System.nanoTime();
        require(PlayerSlot.activate(fgPlayer), "fgPlayer replaces bgPlayer cleanly");
        long elapsedMs = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - startNs);
        require(elapsedMs < 1000L, "replacement teardown should be fast, took " + elapsedMs + "ms");
        require(!firstAlive.get(), "old player must no longer be alive");
        require(gameLockOwner.compareAndSet(null, "second"),
                "replacement player must immediately acquire game lock without RESTORE_RUNNING");
        PlayerSlot.release(fgPlayer);
        oldGl.shutdown();

        // 3. Fast path: when already dead, awaitTeardown returns immediately without queueing.
        AtomicBoolean queued = new AtomicBoolean(false);
        require(PlayerSlot.awaitTeardown(() -> false, r -> queued.set(true), () -> {}, 2000L),
                "dead player needs no wait");
        require(!queued.get(), "dead player must not queue unnecessary work");

        // 4. Spontaneous GL thread exit: queue never runs, but isAlive flips false -> returns early without 2s stall.
        AtomicBoolean dyingAlive = new AtomicBoolean(true);
        Thread killer = new Thread(() -> {
            try { Thread.sleep(40L); } catch (InterruptedException ignored) {}
            dyingAlive.set(false);
        });
        killer.start();
        long earlyStart = System.nanoTime();
        boolean earlyStopped = PlayerSlot.awaitTeardown(dyingAlive::get, r -> {}, () -> {}, 2000L);
        long earlyMs = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - earlyStart);
        killer.join(1000L);
        require(earlyStopped, "spontaneous GL exit must be detected");
        require(earlyMs < 800L, "spontaneous exit must not wait for full 2s timeout, took " + earlyMs + "ms");

        // 5. Stuck GL thread: awaitTeardown bounds the wait and returns false instead of deadlocking.
        long stuckStart = System.nanoTime();
        boolean stuckResult = PlayerSlot.awaitTeardown(() -> true, r -> {}, () -> {}, 120L);
        long stuckMs = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - stuckStart);
        require(!stuckResult, "stuck GL thread must report timeout rather than success");
        require(stuckMs >= 90L && stuckMs < 1000L, "timeout must stay bounded, took " + stuckMs + "ms");

        // 6. Teardown timeout guard: when the previous session is still alive after awaitTeardown times out,
        //    the replacement Activity must NOT start a second GLThread or call nativeCreate; instead it runs
        //    its timeout abort handler and leaves the active slot pointing to the still-living session.
        PlayerSlot.resetForTest();
        AtomicBoolean stuckAlive = new AtomicBoolean(true);
        AtomicInteger nativeCreateCalls = new AtomicInteger(0);
        AtomicInteger timeoutAborts = new AtomicInteger(0);
        PlayerSlot.Handle stuckSession = () -> PlayerSlot.awaitTeardown(stuckAlive::get, r -> {}, () -> {}, 120L);
        PlayerSlot.Handle replacement = () -> true;

        require(PlayerSlot.activate(stuckSession, timeoutAborts::incrementAndGet), "initial stuck session activates");
        nativeCreateCalls.incrementAndGet();

        boolean activated = PlayerSlot.activate(replacement, timeoutAborts::incrementAndGet);
        if (activated) {
            // Production PlayerActivity.onCreate would create GLSurfaceView and call nativeCreate here.
            nativeCreateCalls.incrementAndGet();
        }
        require(!activated, "replacement must be refused when old session teardown times out");
        require(timeoutAborts.get() == 1, "timeout abort handler must run exactly once, got " + timeoutAborts.get());
        require(nativeCreateCalls.get() == 1,
                "parallel nativeCreate must never start while old session is alive, calls=" + nativeCreateCalls.get());
        require(PlayerSlot.current() == stuckSession,
                "timed-out replacement must not overwrite active slot");

        // Late onDestroy of the aborted replacement must not clear the still-living session.
        PlayerSlot.release(replacement);
        require(PlayerSlot.current() == stuckSession, "releasing aborted replacement keeps stuck session in slot");

        // Once the old session eventually finishes on its own, a fresh launch succeeds cleanly.
        stuckAlive.set(false);
        PlayerSlot.Handle recovery = () -> true;
        boolean recovered = PlayerSlot.activate(recovery, timeoutAborts::incrementAndGet);
        if (recovered) {
            nativeCreateCalls.incrementAndGet();
        }
        require(recovered, "replacement succeeds once old session is actually dead");
        require(timeoutAborts.get() == 1, "no timeout abort after old session died");
        require(nativeCreateCalls.get() == 2, "fresh session runs nativeCreate once old session is dead");
        require(PlayerSlot.current() == recovery, "recovery session now owns slot");

        // 7. onDestroy teardown timeout guard: if teardownSession(false) times out while the core is still alive,
        //    onDestroy must NOT release the active slot (and triggers the controlled :player process reset),
        //    so a later launch cannot encounter an empty slot and start a concurrent nativeCreate.
        PlayerSlot.resetForTest();
        AtomicBoolean destroyStuckAlive = new AtomicBoolean(true);
        AtomicInteger destroyResets = new AtomicInteger(0);
        AtomicInteger laterStartAborts = new AtomicInteger(0);
        AtomicInteger laterNativeCreates = new AtomicInteger(0);
        PlayerSlot.Handle dyingStuck = () -> PlayerSlot.awaitTeardown(destroyStuckAlive::get, r -> {}, () -> {}, 120L);
        PlayerSlot.Handle laterLaunch = () -> true;

        require(PlayerSlot.activate(dyingStuck, laterStartAborts::incrementAndGet), "initial session activates");
        laterNativeCreates.incrementAndGet();

        // Simulate PlayerActivity.onDestroy() timing out while the GL thread is still alive.
        boolean destroyStopped = PlayerSlot.awaitTeardown(destroyStuckAlive::get, r -> {}, () -> {}, 120L);
        require(!destroyStopped, "onDestroy teardown must report timeout while core is alive");
        boolean destroyReleased = PlayerSlot.releaseIfStopped(dyingStuck, destroyStopped, destroyResets::incrementAndGet);
        require(!destroyReleased, "releaseIfStopped must refuse to clear slot on teardown timeout");
        require(destroyResets.get() == 1, "onDestroy timeout must trigger controlled :player reset once, got " + destroyResets.get());
        require(PlayerSlot.current() == dyingStuck, "slot must remain occupied while old core is still alive");

        // Even before process kill completes (or without process kill), a later launch must NOT see an empty slot.
        boolean laterActivated = PlayerSlot.activate(laterLaunch, laterStartAborts::incrementAndGet);
        if (laterActivated) {
            laterNativeCreates.incrementAndGet();
        }
        require(!laterActivated, "later launch must be refused while destroyed session's core is still alive");
        require(laterStartAborts.get() == 1, "later launch must trigger timeout abort once, got " + laterStartAborts.get());
        require(laterNativeCreates.get() == 1,
                "later launch must never call nativeCreate against an occupied stuck session, calls=" + laterNativeCreates.get());

        // Normal onDestroy after teardown succeeds clears the slot without triggering a reset.
        destroyStuckAlive.set(false);
        require(PlayerSlot.releaseIfStopped(dyingStuck, true, destroyResets::incrementAndGet),
                "releaseIfStopped succeeds once teardown stopped");
        require(PlayerSlot.current() == null, "clean onDestroy clears slot");
        require(destroyResets.get() == 1, "clean onDestroy must not trigger process reset");

        // Stale non-active handle timing out in onDestroy must neither clear the newer active handle nor reset :player.
        require(PlayerSlot.activate(laterLaunch, laterStartAborts::incrementAndGet), "fresh launch activates after clean release");
        require(PlayerSlot.releaseIfStopped(dyingStuck, false, destroyResets::incrementAndGet),
                "stale handle timeout must not block or reset a newer active session");
        require(PlayerSlot.current() == laterLaunch, "stale handle timeout must keep newer session active");
        require(destroyResets.get() == 1, "stale handle timeout must not kill newer session's process");

        PlayerSlot.resetForTest();
        System.out.println("PlayerSlotTest ok");
    }
}
