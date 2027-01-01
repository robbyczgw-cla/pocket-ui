package xyz.pocketui.app;

import android.content.Intent;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicLong;

/** Which bytes of a file count, who may still read a folder, and work that hangs. */
public final class MediaFilesTest {
    private static int checks;
    private static void is(Object got, Object want, String what) {
        checks++;
        if (!(want == null ? got == null : want.equals(got))) throw new AssertionError(what + ": " + got + ", not " + want);
    }

    public static void main(String[] args) throws Exception {
        ranges();
        rights();
        names();
        jobs();
        System.out.println("MediaFilesTest: " + checks + " checks");
    }

    private static String range(long offset, long length, long size) {
        try { long[] r = MediaFiles.range(offset, length, size); return r[0] + "+" + r[1]; } catch (MediaFiles.Refused e) { return e.getMessage(); }
    }
    private static void ranges() {
        is(range(0, 100, 100), "0+100", "a whole file");
        is(range(6, 4, 15), "6+4", "a part with strange bytes before and after it");
        is(range(0, -1, 100), "0+100", "no length said: the whole file");
        is(range(6, -1, 100), "BadRange", "no length, but not from the start: nobody knows where it ends");
        is(range(-1, 4, 100), "BadRange", "before the file");
        is(range(101, 1, 100), "BadRange", "behind it");
        is(range(100, 1, 100), "BadRange", "at its end");
        is(range(99, 2, 100), "BadRange", "over its end");
        is(range(1, Long.MAX_VALUE, 100), "BadRange", "so long that a sum turns negative");
        is(range(0, 0, 100), "BadRange", "nothing");
        is(range(0, -1, 0), "BadRange", "an empty file");
        is(range(0, -2, 100), "BadRange", "a length that is no length");
    }

    private static void rights() {
        int read = Intent.FLAG_GRANT_READ_URI_PERMISSION, write = Intent.FLAG_GRANT_WRITE_URI_PERMISSION;
        List<String> none = Collections.emptyList(), it = Arrays.asList("other", "tree");
        is(MediaFiles.giveBack("tree", none, none), read | write, "nobody needs it");
        is(MediaFiles.giveBack("tree", it, none), 0, "the games are in there: they need to write too");
        is(MediaFiles.giveBack("tree", none, it), write, "the music is in there: it can still be read");
        is(MediaFiles.giveBack("tree", it, it), 0, "both");
    }

    private static void names() {
        is(MediaFiles.storage("1A2B-3C4D:Movies/Film.mkv"), "1A2B-3C4D", "a card");
        is(MediaFiles.storage("nonsense"), "?", "no storage named");
        is(MediaFiles.storage(":x"), "?", "an empty one");
        is(MediaFiles.litter("._Film.mkv") && MediaFiles.litter("$Recycle.Bin"), true, "a computer's own files");
        is(MediaFiles.litter("Film.mkv"), false, "a film");
    }

    private static String take(MediaFiles.Jobs jobs, long id) throws InterruptedException {
        String said = null;
        for (int i = 0; i < 200 && said == null; i++) said = jobs.take(id, 50);
        return said;
    }
    private static void jobs() throws Exception {
        AtomicLong now = new AtomicLong();
        MediaFiles.Jobs jobs = new MediaFiles.Jobs(2, 8_000, now::get);
        is(take(jobs, jobs.begin(j -> new MediaFiles.Jobs.Result("done", null))), "done", "work is done");
        is(take(jobs, jobs.begin(j -> { throw new MediaFiles.Refused("Permission"); })), "!Permission", "a right that was taken back has its name");
        is(take(jobs, jobs.begin(j -> { throw new IllegalStateException(); })), "!Unreadable", "whatever else a provider throws");

        // A listing may take long as long as something comes.
        CountDownLatch step = new CountDownLatch(1), stepped = new CountDownLatch(1);
        long slow = jobs.begin(j -> { step.await(); j.progress(); stepped.countDown(); new CountDownLatch(1).await(200, TimeUnit.MILLISECONDS); return new MediaFiles.Jobs.Result("list", null); });
        now.set(7_000);
        is(jobs.take(slow, 0), null, "still at it");
        step.countDown();
        stepped.await();
        now.set(14_000);
        is(take(jobs, slow), "list", "a step came at seven seconds: the time counts from there");

        // Two hang: the third is refused at once. What the first brings much later is closed.
        now.set(20_000);
        CountDownLatch free = new CountDownLatch(1), closed = new CountDownLatch(1);
        AtomicInteger cancelled = new AtomicInteger();
        MediaFiles.Jobs.Work hangs = j -> {
            j.onStop(cancelled::incrementAndGet);
            stepped.await();
            free.await();
            return new MediaFiles.Jobs.Result("late", closed::countDown);
        };
        long a = jobs.begin(hangs), b = jobs.begin(hangs);
        AtomicInteger unused = new AtomicInteger();
        long c = jobs.begin(j -> new MediaFiles.Jobs.Result("never", null), unused::incrementAndGet);
        is(c > 0, true, "two at work are no reason to refuse");
        Thread.sleep(100);
        now.set(28_001);
        is(jobs.begin(hangs), -1L, "two that hang are");
        is(jobs.take(a, 0), "!TimedOut", "eight seconds");
        is(cancelled.get(), 1, "it was told to stop");
        jobs.drop(c);
        is(unused.get(), 1, "a job that never ran closes what it was given");
        free.countDown();
        is(closed.await(5, TimeUnit.SECONDS), true, "a file that comes too late is closed");
        is(jobs.take(a, 0), "!Gone", "and nobody gets it");
        jobs.drop(b);
        is(take(jobs, jobs.begin(j -> new MediaFiles.Jobs.Result("again", null))), "again", "both threads are free");

        // The answer comes in the very moment its job is given up: after it was taken off the list, before it is told to stop.
        CountDownLatch go = new CountDownLatch(1), shut = new CountDownLatch(1);
        Thread me = Thread.currentThread();
        java.util.concurrent.atomic.AtomicReference<MediaFiles.Jobs> of = new java.util.concurrent.atomic.AtomicReference<>();
        java.util.concurrent.atomic.AtomicBoolean between = new java.util.concurrent.atomic.AtomicBoolean();
        MediaFiles.Jobs tight = new MediaFiles.Jobs(1, 8_000, () -> {
            if (Thread.currentThread() == me && between.compareAndSet(true, false)) {
                go.countDown();
                // The only thread is free again once the answer is there.
                try { for (int i = 0; i < 100 && of.get().busy() > 0; i++) Thread.sleep(20); } catch (InterruptedException e) { throw new IllegalStateException(e); }
            }
            return 0;
        });
        of.set(tight);
        long e = tight.begin(j -> { go.await(); return new MediaFiles.Jobs.Result("open", shut::countDown); });
        between.set(true);
        tight.drop(e);
        is(between.get(), false, "the moment was there");
        is(shut.await(2, TimeUnit.SECONDS), true, "the file is closed all the same");

        // An answer nobody fetches is closed as well.
        CountDownLatch left = new CountDownLatch(1);
        long d = jobs.begin(j -> new MediaFiles.Jobs.Result("open", left::countDown));
        Thread.sleep(100);
        jobs.drop(d);
        is(left.await(5, TimeUnit.SECONDS), true, "the page was left");
    }
}
