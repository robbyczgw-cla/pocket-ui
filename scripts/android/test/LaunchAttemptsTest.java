package xyz.pocketui.app;

import android.content.ContentResolver;
import android.content.Intent;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageInfo;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.os.Handler;
import java.io.File;
import java.nio.file.Files;
import java.util.List;
import java.util.concurrent.Callable;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

/**
 * A game's start in Java, from the native loop's call to Android: the app's own PocketBase, EmulatorIntents, Extras and
 * LaunchNote with a UI thread of the test's. Android's package list, its startActivity and the storage hang when the test
 * says so. Run by scripts/android/test/launch-attempts.sh.
 */
public final class LaunchAttemptsTest {
    private static final String PSP = "org.ppsspp.ppsspp";
    private static final String DOCUMENT = "content://provider/tree/roms/document/psp-game";

    private static void check(boolean ok, String why) {
        if (!ok) throw new AssertionError(why);
    }

    /** `what` answers soon, on whichever thread it is asked. */
    private static <T> T soon(String who, Callable<T> what) throws Exception {
        java.util.concurrent.FutureTask<T> task = new java.util.concurrent.FutureTask<>(what);
        Thread t = new Thread(task, "native-loop");
        t.setDaemon(true);
        t.start();
        try { return task.get(5, TimeUnit.SECONDS); }
        catch (java.util.concurrent.TimeoutException e) { throw new AssertionError(who + " stands still"); }
    }

    private static void uiThreadAnswers(String when) throws Exception {
        try { Handler.UI.submit(() -> { }).get(5, TimeUnit.SECONDS); }
        catch (java.util.concurrent.TimeoutException e) { throw new AssertionError("Android's UI thread stands still " + when); }
    }

    private static void until(String what, Callable<Boolean> is) throws Exception {
        for (long end = System.nanoTime() + 10_000_000_000L; !is.call(); Thread.sleep(2))
            check(System.nanoTime() < end, "never came: " + what);
    }

    /** Every worker of a start is through, and what it left for the UI thread too. */
    private static void workersDone() throws Exception {
        for (int i = 0; i < 2; i++) {
            until("the end of the start's threads", () -> {
                for (Thread t : Thread.getAllStackTraces().keySet()) if (t.isAlive() && t.getName().startsWith("pocket-launch")) return false;
                return true;
            });
            uiThreadAnswers("after a start");
        }
    }

    /** The shelf's Activity on a device with PPSSPP. */
    private static final class View extends PocketBase {
        final File files;
        final List<Intent> started = new CopyOnWriteArrayList<>();
        /** The playing note's first line as each Activity started. */
        final List<String> noteAtStart = new CopyOnWriteArrayList<>();
        volatile CountDownLatch lookUp, opening;
        volatile boolean installed = true, focus = true;
        volatile RuntimeException refuses;
        /** The native loop closed the start with this number; its call to say so may not have got here. */
        volatile long closed;
        /** What the native loop heard of the hand-overs it let through. */
        final List<String> taken = new CopyOnWriteArrayList<>();
        /** The provider's answers to the next look at a document, and to the next stream's second read. */
        volatile CountDownLatch look, stream;

        View(File files) { this.files = files; }

        @Override public void runOnUiThread(Runnable r) {
            if (Thread.currentThread().getName().equals("main-ui")) r.run(); else Handler.UI.execute(r);
        }
        @Override public void startActivity(Intent intent) {
            check(Thread.currentThread().getName().equals("main-ui"), "startActivity on the UI thread");
            CountDownLatch slow = opening;
            if (slow != null) await(slow);
            if (refuses != null) throw refuses;
            noteAtStart.add(playing());
            started.add(intent);
        }
        String playing() {
            return Extras.read(new File(files, "extras/playing")).split("\n")[0];
        }
        @Override public boolean hasWindowFocus() { return focus; }
        @Override public File getFilesDir() { return files; }
        /** The provider: `file:` and a path is a document. */
        private final ContentResolver provider = new ContentResolver() {
            private File file(android.net.Uri u) { return new File(u.toString().substring(5)); }
            @Override public java.io.InputStream openInputStream(android.net.Uri u) throws java.io.IOException {
                CountDownLatch hangs = stream;
                stream = null;
                return new java.io.FileInputStream(file(u)) {
                    private boolean first = true;
                    @Override public int read(byte[] b) throws java.io.IOException {
                        if (!first && hangs != null) await(hangs);
                        first = false;
                        return super.read(b);
                    }
                };
            }
            @Override public android.os.ParcelFileDescriptor openFileDescriptor(android.net.Uri u, String mode) throws java.io.IOException {
                return new android.os.ParcelFileDescriptor(file(u));
            }
            @Override public android.database.Cursor query(android.net.Uri u, String[] fields, String a, String[] b, String c) {
                CountDownLatch hangs = look;
                look = null;
                if (hangs != null) await(hangs);
                return null;
            }
        };
        @Override public ContentResolver getContentResolver() { return provider; }
        @Override public Object getSystemService(String name) { return null; }
        @Override public PackageManager getPackageManager() {
            // Whoever asks while the list hangs gets the answer of then, as a real call does.
            CountDownLatch hangs = lookUp;
            return new PackageManager() {
                private boolean there() {
                    if (hangs != null) { await(hangs); return false; }
                    return installed;
                }
                @Override public PackageInfo getPackageInfo(String name, int flags) { return null; }
                @Override public PackageInstaller getPackageInstaller() { return null; }
                @Override public ResolveInfo resolveActivity(Intent intent, int flags) {
                    return there() && intent.getComponent() != null && PSP.equals(intent.getComponent().getPackageName()) ? new ResolveInfo() : null;
                }
                @Override public Intent getLaunchIntentForPackage(String pkg) { return there() ? new Intent(Intent.ACTION_MAIN) : null; }
                @Override public ApplicationInfo getApplicationInfo(String name, int flags) { return new ApplicationInfo(); }
            };
        }
        private static void await(CountDownLatch l) {
            try { l.await(); } catch (InterruptedException e) { throw new IllegalStateException(e); }
        }
        @Override protected boolean dialogs() { return false; }
        @Override protected boolean nativeBack() { return false; }
        @Override protected void nativeConfigurationChanged() { }
        @Override protected void nativePadGone() { }
        @Override protected String nativePrepareDocument(int fd, String key, String name) { return ""; }
        protected boolean nativeLaunchWanted(long n, boolean taking) { return n != closed; }
        protected void nativeLaunchTaken(long n, boolean handed, String why) { taken.add(n + (handed ? " handed" : " " + why)); }
    }

    /** The native loop's numbers. */
    private static long attempt;

    /** A way into another app: by the game's path, by its document, and an Android game. */
    private enum Way {
        PATH, DOCUMENT_URI, ANDROID_GAME;
        String start(View v, File game, String n) throws Exception {
            return soon("the shelf", () -> this == PATH ? v.launchApp(n, game.getPath(), PSP, "psp")
                : this == DOCUMENT_URI ? v.launchGame(n, DOCUMENT, "psp/game.iso", "psp", PSP) : v.launchGameApp(n, PSP));
        }
    }

    private static String next() { return Long.toString(++attempt); }

    private static void ends(View v, String n, String how) throws Exception {
        until("start " + n + " " + how.trim(), () -> {
            String is = v.launchOutcome(n);
            check(is.equals(how) || !is.startsWith("failed"), "start " + n + " isn't " + how.trim() + " but " + is);
            return is.equals(how);
        });
    }

    public static void main(String[] args) throws Exception {
        File dir = Files.createTempDirectory("launch-attempts").toFile();
        File game = new File(dir, "game.iso");
        Files.write(game.toPath(), new byte[] {1});
        for (Way way : Way.values()) {
            hangingLookUp(new View(folder(dir)), way, game);
            failsBeforeTheHandOver(new View(folder(dir)), way, game);
            cancelledOnTheUiThreadsDoorstep(new View(folder(dir)), way, game);
            handOverUnderWay(new View(folder(dir)), way, game);
            androidRefuses(new View(folder(dir)), way, game);
            theSceneHoldsIt(new View(folder(dir)), way, game);
            closedThoughItsCancelNeverCame(new View(folder(dir)), way, game);
            theNativeLoopHearsHowItEnded(new View(folder(dir)), way, game);
        }
        for (boolean set : new boolean[] {false, true}) {
            homeWhileTheStorageHangsUnderACopy(new View(folder(dir)), set);
            anEarlierStartsLateCopyLeavesTheNextAlone(new View(folder(dir)), set);
        }
        storageThatHangs(new View(folder(dir)), game);
        aLateNoteLeavesTheNextStartAlone(new View(folder(dir)), game);
        ourPlayerRefused(new View(folder(dir)), game);
        anAppWaitsForTheWindow(new View(folder(dir)));
        System.out.println("LaunchAttemptsTest ok");
    }

    private static File folder(File dir) throws Exception { return Files.createTempDirectory(dir.toPath(), "files").toFile(); }

    /** The look for the app hangs past the shelf's limit: cancelled, nothing opens later, the next start is a start. */
    private static void hangingLookUp(View v, Way way, File game) throws Exception {
        String old = next();
        CountDownLatch hangs = v.lookUp = new CountDownLatch(1);
        check(way.start(v, game, old).isEmpty(), way + ": on its way");
        uiThreadAnswers("while Android looks for the app");
        check(v.launchOutcome(old).equals("preparing"), way + ": still being made ready");
        check(v.cancelLaunch(old).equals("stopped"), way + ": the shelf gives it up");
        v.lookUp = null;
        String again = next();
        check(way.start(v, game, again).isEmpty(), way + ": the next start isn't refused for the old one");
        ends(v, again, "handed");
        // Now the old look comes back, with "no such app".
        hangs.countDown();
        workersDone();
        check(v.launchOutcome(again).equals("handed"), way + ": the old answer changes nothing");
        check(v.launchOutcome(old).equals("unknown"), way + ": the old start stays over");
        check(v.started.size() == 1, way + ": one Activity, not " + v.started.size());
        check(way != Way.PATH || v.playing().equals(PSP), "the running game keeps its note");
    }

    private static void failsBeforeTheHandOver(View v, Way way, File game) throws Exception {
        v.installed = false;
        String n = next();
        check(way.start(v, game, n).isEmpty(), way + ": on its way");
        ends(v, n, way == Way.ANDROID_GAME ? "failed\nmissing" : "failed\nNo compatible emulator installed (" + PSP + ")");
        workersDone();
        check(v.launchOutcome(n).startsWith("failed"), way + ": the reason is there for every look, not once");
        check(v.started.isEmpty() && !new File(v.files, "extras/playing").exists(), way + ": nothing started, nothing noted");
    }

    /** Ready, and its start is queued behind something else on the UI thread as the player goes Home. */
    private static void cancelledOnTheUiThreadsDoorstep(View v, Way way, File game) throws Exception {
        CountDownLatch busy = new CountDownLatch(1);
        Handler.UI.execute(() -> View.await(busy));
        String n = next();
        check(way.start(v, game, n).isEmpty(), way + ": on its way");
        until("the start's threads", () -> {
            for (Thread t : Thread.getAllStackTraces().keySet()) if (t.getName().startsWith("pocket-launch")) return false;
            return true;
        });
        check(v.cancelLaunch(n).equals("stopped"), way + ": Android doesn't have it yet");
        busy.countDown();
        workersDone();
        check(v.started.isEmpty(), way + ": no game over the home screen");
        check(!new File(v.files, "extras/playing").exists(), way + ": no note of a game that never came");
    }

    /** Android is opening the app as the limit runs out: that start isn't cancelled, its result counts. */
    private static void handOverUnderWay(View v, Way way, File game) throws Exception {
        CountDownLatch opens = v.opening = new CountDownLatch(1);
        String n = next();
        check(way.start(v, game, n).isEmpty(), way + ": on its way");
        ends(v, n, "handing");
        check(v.cancelLaunch(n).equals("handing"), way + ": too late to cancel");
        opens.countDown();
        ends(v, n, "handed");
        workersDone();
        check(v.started.size() == 1 && v.cancelLaunch(n).equals("handed"), way + ": the game is out");
    }

    private static void androidRefuses(View v, Way way, File game) throws Exception {
        v.refuses = new SecurityException("not allowed");
        String n = next();
        check(way.start(v, game, n).isEmpty(), way + ": on its way");
        ends(v, n, "failed\nopen");
        workersDone();
        check(!new File(v.files, "extras/playing").exists() && !new File(v.files, "last-app-game-" + PSP).exists(), way + ": no note of a game that never came");
    }

    private static void theSceneHoldsIt(View v, Way way, File game) throws Exception {
        String n = next();
        check((way == Way.ANDROID_GAME ? v.holdAppLaunch(n) : v.holdLaunch(n)).isEmpty(), way + ": held");
        check(way.start(v, game, n).isEmpty(), way + ": on its way");
        workersDone();
        check(v.started.isEmpty() && !new File(v.files, "extras/playing").exists(), way + ": the scene plays, no game and no note yet");
        soon("the shelf", () -> v.releaseLaunch(n));
        ends(v, n, "handed");
        // Home during the next one's scene.
        String home = next();
        v.holdLaunch(home);
        way.start(v, game, home);
        workersDone();
        check(v.cancelLaunch(home).equals("stopped"), way + ": Home during the scene");
        v.releaseLaunch(home);
        workersDone();
        check(v.started.size() == 1, way + ": nothing comes up after Home");
    }

    /** The call that cancels a start failed on its way into Java: the shelf has its buttons again, so no game may come. */
    private static void closedThoughItsCancelNeverCame(View v, Way way, File game) throws Exception {
        CountDownLatch busy = new CountDownLatch(1);
        Handler.UI.execute(() -> View.await(busy));
        String n = next();
        check(way.start(v, game, n).isEmpty(), way + ": on its way");
        until("the start's threads", () -> {
            for (Thread t : Thread.getAllStackTraces().keySet()) if (t.getName().startsWith("pocket-launch")) return false;
            return true;
        });
        v.closed = Long.parseLong(n);
        busy.countDown();
        workersDone();
        check(v.started.isEmpty(), way + ": no game over the shelf");
        check(!new File(v.files, "extras/playing").exists(), way + ": no note of a game that never came");
        check(!PocketBase.launchUnderway(), way + ": nothing is on its way any more");
        String again = next();
        check(way.start(v, game, again).isEmpty(), way + ": the next start is on its way");
        ends(v, again, "handed");
        workersDone();
        check(v.started.size() == 1, way + ": one game");
    }

    private static void theNativeLoopHearsHowItEnded(View v, Way way, File game) throws Exception {
        String n = next();
        way.start(v, game, n);
        ends(v, n, "handed");
        workersDone();
        v.refuses = new SecurityException("not allowed");
        String no = next();
        way.start(v, game, no);
        ends(v, no, "failed\nopen");
        workersDone();
        check(v.taken.equals(java.util.Arrays.asList(n + " handed", no + " open")), way + ": " + v.taken);
    }

    private static final String KEY = "0123456789abcdef";

    /** A game of a picked folder, which our player gets as a copy: one file, or a sheet and its track. */
    private static String copied(View v, String n, boolean set, File folder) throws Exception {
        File core = new File(v.files, "android-cores/swanstation/libswanstation_libretro.so");
        core.getParentFile().mkdirs();
        Files.write(core.toPath(), new byte[] {1});
        String name = set ? "Game.cue" : "Game.bin";
        String parts = set ? "[{\"uri\":\"file:" + new File(folder, "Track.bin") + "\",\"name\":\"Track.bin\"}]" : "[]";
        return soon("the shelf", () -> v.launchInternal(n, "file:" + new File(folder, name), name, "swanstation", KEY, "Game", "psx", "{}", parts, "[]"));
    }

    private static File documents(View v, String bytes) throws Exception {
        File folder = new File(v.files, "documents");
        folder.mkdirs();
        for (String name : new String[] {"Game.bin", "Game.cue", "Track.bin"}) Files.write(new File(folder, name).toPath(), (name + " " + bytes).getBytes("UTF-8"));
        return folder;
    }

    private static void copyIs(View v, boolean set, String bytes) throws Exception {
        File copy = new File(v.files, "content/" + KEY);
        for (String name : set ? new String[] {"Game.cue", "Track.bin"} : new String[] {"Game.bin"})
            check(Extras.read(new File(copy, name)).equals(name + " " + bytes), name + " is the copy of " + bytes + ": " + Extras.read(new File(copy, name)));
        for (String left : copy.list()) check(!left.endsWith(".part"), "left over: " + left);
    }

    private static boolean inside(String method) {
        for (java.util.Map.Entry<Thread, StackTraceElement[]> t : Thread.getAllStackTraces().entrySet())
            if (t.getKey().getName().equals("pocket-content")) for (StackTraceElement at : t.getValue()) if (at.getMethodName().equals(method)) return true;
        return false;
    }

    private static void copiesDone() throws Exception {
        until("the end of the copies", () -> {
            for (Thread t : Thread.getAllStackTraces().keySet()) if (t.isAlive() && t.getName().equals("pocket-content")) return false;
            return true;
        });
        workersDone();
    }

    /** All the time the view may take to go behind (`brief_settle::BUDGET`): Android's UI thread waits for it. */
    private static final long BUDGET_MS = 1200;

    /**
     * Home while the kernel doesn't come back from putting a finished copy in its place: the native loop's cancel is
     * through at once. The next start of the game waits for the storage, not the shelf, and its copy is its own.
     */
    private static void homeWhileTheStorageHangsUnderACopy(View v, boolean set) throws Exception {
        File folder = documents(v, "one");
        File last = new File(v.files, "content/" + KEY + "/" + (set ? "Track.bin" : "Game.bin"));
        last.getParentFile().mkdirs();
        File card = new File(last.getPath() + ".hangs");
        check(new ProcessBuilder("mkfifo", card.getPath()).inheritIO().start().waitFor() == 0, "mkfifo");
        String old = next();
        check(copied(v, old, set, folder).isEmpty(), "on its way");
        until("the copy's rename", () -> inside("renameTo"));
        Thread.sleep(50);
        check(inside("renameTo") && !last.exists(), "the storage hangs in the rename");
        java.util.concurrent.FutureTask<String> home = new java.util.concurrent.FutureTask<>(() -> v.cancelLaunch(old));
        Thread loop = new Thread(home, "native-loop");
        loop.setDaemon(true);
        long began = System.nanoTime();
        loop.start();
        try { check(home.get(BUDGET_MS, TimeUnit.MILLISECONDS).equals("stopped"), "Home cancels the start"); }
        catch (java.util.concurrent.TimeoutException e) { throw new AssertionError((set ? "set" : "file") + ": Home stands still, over " + BUDGET_MS + " ms, while the storage hangs"); }
        System.out.println("  Home while a copy's rename hangs (" + (set ? "set" : "file") + "): " + (System.nanoTime() - began) / 1000 + " us");
        documents(v, "two");
        String again = next();
        check(copied(v, again, set, folder).isEmpty(), "the next start is on its way");
        uiThreadAnswers("while the storage hangs");
        check(soon("the shelf", () -> v.launchOutcome(again)).equals("preparing"), "and waits for the storage");
        File aside = new File(v.files, "aside");
        check(card.renameTo(aside), "pipe aside");
        new java.io.FileOutputStream(aside).close();
        ends(v, again, "handed");
        copiesDone();
        check(v.started.size() == 1, "one game, not " + v.started.size());
        copyIs(v, set, "two");
    }

    /** The provider lets the first start go on when the next is in the middle of its copy: the first touches nothing. */
    private static void anEarlierStartsLateCopyLeavesTheNextAlone(View v, boolean set) throws Exception {
        File folder = documents(v, "one");
        CountDownLatch looks = v.look = new CountDownLatch(1);
        String old = next();
        check(copied(v, old, set, folder).isEmpty(), "on its way");
        until("the first look", () -> v.look == null);
        check(v.cancelLaunch(old).equals("stopped"), "given up");
        CountDownLatch reads = v.stream = new CountDownLatch(1);
        String again = next();
        check(copied(v, again, set, folder).isEmpty(), "the next start is on its way");
        until("the next start's copy", () -> v.stream == null && inside("await") && new File(v.files, "content/" + KEY).list().length > 0);
        Thread.sleep(50);
        looks.countDown();
        until("the end of the first", () -> {
            int copies = 0;
            for (Thread t : Thread.getAllStackTraces().keySet()) if (t.isAlive() && t.getName().equals("pocket-content")) copies++;
            return copies == 1;
        });
        reads.countDown();
        ends(v, again, "handed");
        copiesDone();
        copyIs(v, set, "one");
    }

    /** A file whose writer waits until somebody reads: a card that doesn't answer. */
    private static File hang(View v) throws Exception {
        File lock = new File(v.files, "extras/press-locked.tmp");
        lock.getParentFile().mkdirs();
        check(new ProcessBuilder("mkfifo", lock.getPath()).inheritIO().start().waitFor() == 0, "mkfifo");
        return lock;
    }

    private static void answer(View v, File card) throws Exception {
        File aside = new File(v.files, "card");
        check(card.renameTo(aside), "card aside");
        try (java.io.InputStream in = new java.io.FileInputStream(aside)) { while (in.read() >= 0) { } }
    }

    /** The playing note is synced to the storage before the app opens, and never on the UI thread. */
    private static void storageThatHangs(View v, File game) throws Exception {
        File card = hang(v);
        String n = next();
        check(Way.PATH.start(v, game, n).isEmpty(), "on its way");
        until("the note's write", () -> {
            for (Thread t : Thread.getAllStackTraces().keySet()) for (StackTraceElement at : t.getStackTrace()) if (at.getClassName().endsWith(".LaunchNote")) return true;
            return false;
        });
        uiThreadAnswers("while the storage hangs");
        check(v.started.isEmpty() && v.launchOutcome(n).equals("preparing"), "no app before its note is written");
        answer(v, card);
        ends(v, n, "handed");
        workersDone();
        check(v.noteAtStart.size() == 1 && v.noteAtStart.get(0).equals(PSP), "the note is there as the app opens: " + v.noteAtStart);
        check(Extras.read(new File(v.files, "last-app-game-" + PSP)).startsWith(PSP + "\n" + game.getAbsolutePath()), "the app's last game is kept after its start");
    }

    private static void aLateNoteLeavesTheNextStartAlone(View v, File game) throws Exception {
        File card = hang(v);
        String old = next();
        Way.PATH.start(v, game, old);
        until("the old note's write", () -> Extras.playingLaunch(v).isEmpty() && card.exists());
        Thread.sleep(50);
        check(v.cancelLaunch(old).equals("stopped"), "given up");
        String again = next();
        check(Way.PATH.start(v, game, again).isEmpty(), "the next start is on its way");
        answer(v, card);
        ends(v, again, "handed");
        workersDone();
        check(v.started.size() == 1 && v.playing().equals(PSP), "one game, with its own note");
        check(!Extras.playingLaunch(v).isEmpty() && !Extras.pressLocked(v), "the pause menu works over it");
    }

    private static void ourPlayerRefused(View v, File game) throws Exception {
        File core = new File(v.files, "android-cores/snes9x/libsnes9x_libretro.so");
        core.getParentFile().mkdirs();
        Files.write(core.toPath(), new byte[] {1});
        v.refuses = new IllegalStateException("no window");
        String n = next();
        check(soon("the shelf", () -> v.launchPath(n, game.getPath(), "snes9x", "0123456789abcdef", "Game", "snes", "{}", "[]")).isEmpty(), "on its way");
        ends(v, n, "failed\nGame couldn't start: no window");
        // Refused at once: the number is free for the shelf's cancel, and nothing is left on its way.
        String gone = next();
        check(!v.launchPath(gone, game.getPath() + ".gone", "snes9x", "0123456789abcdef", "Game", "snes", "{}", "[]").isEmpty(), "no such file");
        check(v.cancelLaunch(gone).equals("stopped") && !PocketBase.launchUnderway(), "nothing on its way");
    }

    private static void anAppWaitsForTheWindow(View v) throws Exception {
        v.focus = false;
        String n = next();
        check(v.launchGameApp(n, PSP).isEmpty(), "on its way");
        Thread.sleep(150);
        check(v.started.isEmpty() && v.launchOutcome(n).equals("preparing"), "the shade is down: it waits");
        v.focus = true;
        ends(v, n, "handed");
        workersDone();
    }
}
