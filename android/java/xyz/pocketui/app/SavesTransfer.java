package xyz.pocketui.app;

import android.content.ContentResolver;
import android.net.Uri;
import java.io.File;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;

/**
 * Settings → Saves: the export or import on its way, and what it has come to. The file the player picked for an import
 * stays at hand until that import ended or was cancelled (`cancel`, which Rust calls for both): when the saves here changed
 * while it was unpacked, the player chooses again and the same file is unpacked once more. Android's grant to read it lasts
 * as long as the Activity; one that is gone by then is an "import-failed" like any other, before anything moved.
 * What it returns to run is for a worker thread.
 */
final class SavesTransfer {
    private final AtomicReference<String> status = new AtomicReference<>("");
    private final AtomicInteger turn = new AtomicInteger();
    private volatile Uri backup;

    /** What it has come to; said once. Empty while it is still going. */
    String takeStatus() { return status.getAndSet(""); }
    void say(String outcome) { status.set(outcome); }
    /** Ends what is on its way and lets go of the picked file. */
    void cancel() { turn.incrementAndGet(); backup = null; status.set(""); }
    /** Before Android's picker opens for an import: nothing is picked yet. */
    void pick() { backup = null; status.set(""); }

    Runnable write(ContentResolver resolver, Uri target, String plan) {
        int mine = turn.incrementAndGet();
        return () -> done(mine, SaveBackup.write(resolver, target, plan, () -> turn.get() != mine));
    }
    Runnable list(ContentResolver resolver, Uri picked) {
        int mine = turn.incrementAndGet();
        backup = picked;
        return () -> done(mine, SaveBackup.list(resolver, picked));
    }
    /** After the player's answer, and after every further one: unpacks what the plan takes. */
    Runnable unpack(ContentResolver resolver, File root, String plan) {
        Uri picked = backup;
        int mine = turn.incrementAndGet();
        if (picked == null) return () -> done(mine, "import-failed");
        return () -> done(mine, SaveBackup.apply(resolver, picked, root, plan, () -> turn.get() != mine));
    }
    private void done(int mine, String outcome) {
        android.util.Log.i("PocketMvp", "saves: " + outcome.split("\n", 2)[0]);
        if (turn.get() == mine) status.set(outcome);
    }
}
