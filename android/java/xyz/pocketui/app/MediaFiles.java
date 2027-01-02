package xyz.pocketui.app;

import android.app.Activity;
import android.content.ContentResolver;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.UriPermission;
import android.content.res.AssetFileDescriptor;
import android.database.Cursor;
import android.net.Uri;
import android.os.CancellationSignal;
import android.os.ParcelFileDescriptor;
import android.provider.DocumentsContract;
import android.system.ErrnoException;
import android.system.Os;
import android.system.OsConstants;
import android.system.StructStat;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.function.LongSupplier;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * The folders with films and with music: chosen once in Android's own folder picker, read and opened through it, and only ever
 * read. They are kept apart from the games' folders, in a file of their own that no backup and no log holds.
 */
final class MediaFiles {
    static final int PICK_MEDIA_VIDEOS = 54, PICK_MEDIA_MUSIC = 55;
    /** Folders on the device and its cards. Other providers may load from the network or give no real file. */
    static final String PROVIDER = "com.android.externalstorage.documents";
    /** As the library's own limits (`pocket_media::library`). */
    private static final int MAX_DEPTH = 8, MAX_ENTRIES = 80_000, MAX_FILES = 20_000;
    static final long LIMIT_MS = 8_000;

    /** A refusal with the name the native side knows it by. */
    static final class Refused extends IOException {
        Refused(String fault) { super(fault); }
    }

    /**
     * Work that may hang in someone else's process: at most so many threads, each job with a number and a time limit. A job that
     * was given up may still end much later; what it brings then is thrown away and closed.
     */
    static final class Jobs {
        interface Work { Result run(Job job) throws Exception; }
        static final class Result {
            final String text;
            final Runnable discard;
            Result(String text, Runnable discard) { this.text = text; this.discard = discard; }
        }
        static final class Job {
            private final Work work;
            /** For a job that never ran: what it would have closed. */
            private final Runnable unused;
            private final LongSupplier clock;
            private volatile long since, stoppedAt = -1;
            private Runnable stop;
            private Result result;
            /** Nobody will ask for its result any more. */
            private boolean left;
            Job(Work work, Runnable unused, LongSupplier clock) { this.work = work; this.unused = unused; this.clock = clock; since = clock.getAsLong(); }
            /** Something came: the limit counts from here on. */
            void progress() throws Refused {
                if (stoppedAt >= 0) throw new Refused("TimedOut");
                since = clock.getAsLong();
            }
            synchronized void onStop(Runnable stop) {
                this.stop = stop;
                if (stoppedAt >= 0) stop.run();
            }
            private synchronized void halt() {
                if (stoppedAt >= 0) return;
                stoppedAt = clock.getAsLong();
                if (stop != null) stop.run();
            }
        }
        private static final long GRACE_MS = 1_000;
        private final int threads;
        private final long limitMs;
        private final LongSupplier clock;
        private final Map<Long, Job> jobs = new HashMap<>();
        private final ArrayDeque<Job> waiting = new ArrayDeque<>();
        private final HashSet<Job> running = new HashSet<>();
        private long last;

        Jobs(int threads, long limitMs, LongSupplier clock) { this.threads = threads; this.limitMs = limitMs; this.clock = clock; }

        private boolean hangs(Job job) {
            long now = clock.getAsLong(), stopped = job.stoppedAt;
            return stopped >= 0 ? now - stopped > GRACE_MS : now - job.since > limitMs;
        }
        /** The job's number, or -1 at once when every thread hangs. */
        long begin(Work work) { return begin(work, null); }
        synchronized long begin(Work work, Runnable unused) {
            int stuck = 0;
            for (Job job : running) if (hangs(job)) stuck++;
            if (stuck >= threads) return -1;
            Job job = new Job(work, unused, clock);
            jobs.put(++last, job);
            waiting.add(job);
            next();
            return last;
        }
        /** How many are at work. */
        synchronized int busy() { return running.size(); }
        private void next() {
            while (running.size() < threads && !waiting.isEmpty()) {
                Job job = waiting.remove();
                running.add(job);
                Thread thread = new Thread(() -> run(job), "media-files");
                thread.setDaemon(true);
                thread.start();
            }
        }
        private void run(Job job) {
            Result result;
            try {
                job.progress();
                result = job.work.run(job);
            } catch (Refused e) { result = new Result("!" + e.getMessage(), null);
            } catch (Throwable e) { result = new Result("!Unreadable", null); }
            boolean late;
            synchronized (this) {
                running.remove(job);
                late = job.left || job.stoppedAt >= 0;
                if (!late) job.result = result;
                notifyAll();
                next();
            }
            if (late && result.discard != null) result.discard.run();
        }
        /** The answer, once; null while there is none yet. A fault starts with "!". */
        String take(long id, long waitMs) throws InterruptedException {
            Job job;
            synchronized (this) {
                job = jobs.get(id);
                if (job == null) return "!Gone";
                if (job.result == null && waitMs > 0) wait(waitMs);
                if (job.result != null) { jobs.remove(id); return job.result.text; }
                if (clock.getAsLong() - job.since <= limitMs) return null;
            }
            drop(id);
            return "!TimedOut";
        }
        /** Nobody waits for it any more. */
        void drop(long id) {
            Job job;
            Result unused;
            boolean ran;
            synchronized (this) {
                job = jobs.remove(id);
                if (job == null) return;
                // Said in the same breath as it is taken off the list: a result that comes right after this finds nobody.
                job.left = true;
                ran = !waiting.remove(job);
                unused = job.result;
                job.result = null;
            }
            job.halt();
            if (!ran && job.unused != null) job.unused.run();
            if (unused != null && unused.discard != null) unused.discard.run();
        }
    }

    /** The part of a file Android means, checked against the size it has now, before any of it is a number without a sign. */
    static long[] range(long offset, long length, long size) throws Refused {
        if (offset < 0 || size < 0 || offset > size) throw new Refused("BadRange");
        // Android doesn't say how long it is: only the whole file can be meant then.
        if (length == AssetFileDescriptor.UNKNOWN_LENGTH && offset == 0) length = size;
        if (length <= 0 || length > size - offset) throw new Refused("BadRange");
        return new long[] {offset, length};
    }

    /** What to give back of a folder nobody chose here any more: nothing while games or the other media still use it. */
    static int giveBack(String tree, List<String> games, List<String> media) {
        boolean played = games.contains(tree), shown = media.contains(tree);
        if (played) return 0;
        return shown ? Intent.FLAG_GRANT_WRITE_URI_PERMISSION : Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION;
    }

    /** As {@code library::computer_litter}. */
    static boolean litter(String name) {
        return name.startsWith(".") || name.equalsIgnoreCase("System Volume Information") || name.equalsIgnoreCase("$RECYCLE.BIN") || name.equalsIgnoreCase("RECYCLER");
    }

    /** `1A2B-3C4D` of `1A2B-3C4D:Movies`, as `identity::split_document_id`. */
    static String storage(String id) {
        int colon = id.indexOf(':');
        return colon > 0 ? id.substring(0, colon) : "?";
    }

    /** What a folder held when it was read last: the only way from a title to its document. */
    private static final class Index {
        final String tree, storage;
        final Map<String, String> documents = new HashMap<>();
        Index(String tree, String storage) { this.tree = tree; this.storage = storage; }
    }

    private final Context app;
    private final ContentResolver resolver;
    private final Jobs jobs = new Jobs(2, LIMIT_MS, android.os.SystemClock::elapsedRealtime);
    private final Map<String, Index> indexes = new HashMap<>();
    /** The library's request the picker on the screen belongs to; "" for none. */
    private String asked = "", askedKind = "";

    MediaFiles(Context app) { this.app = app.getApplicationContext(); resolver = this.app.getContentResolver(); }

    private SharedPreferences prefs() { return app.getSharedPreferences("media_folders", Context.MODE_PRIVATE); }
    String chosen(String kind) { return prefs().getString(kind, ""); }
    List<String> folders() {
        List<String> all = new ArrayList<>();
        for (String kind : new String[] {"video", "music"}) if (!chosen(kind).isEmpty()) all.add(chosen(kind));
        return all;
    }
    private boolean granted(String tree) { return granted(resolver, tree); }
    /** Whether the folder of `kind` may still be read; also true while none was chosen. */
    boolean mayRead(String kind) {
        String tree = chosen(kind);
        return tree.isEmpty() || granted(tree);
    }
    /** Whether Android still lets this app read the folder. What was opened before reads on without it. */
    static boolean granted(ContentResolver resolver, String tree) {
        for (UriPermission p : resolver.getPersistedUriPermissions()) if (p.isReadPermission() && p.getUri().toString().equals(tree)) return true;
        return false;
    }

    // ---- choosing ----

    private static Intent picker() {
        return new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).putExtra(Intent.EXTRA_LOCAL_ONLY, true)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION);
    }
    /** Some televisions have none, or a stand-in that only says so. */
    boolean canPick() {
        android.content.ComponentName found = picker().resolveActivity(app.getPackageManager());
        return found != null && !found.getPackageName().contains("frameworkpackagestubs");
    }
    interface Picked { void said(String request, String outcome); }
    /** On the main thread. The answer is `yes`, `no` or a fault's name, once. */
    void pick(Activity on, String request, String kind, Picked answer) {
        if (!asked.isEmpty()) { answer.said(request, "Busy"); return; }
        if (!canPick()) { answer.said(request, "NoPicker"); return; }
        Intent intent = picker();
        String before = chosen(kind);
        if (!before.isEmpty()) {
            Uri tree = Uri.parse(before);
            intent.putExtra(DocumentsContract.EXTRA_INITIAL_URI, DocumentsContract.buildDocumentUriUsingTree(tree, DocumentsContract.getTreeDocumentId(tree)));
        }
        asked = request;
        askedKind = kind;
        try { on.startActivityForResult(intent, "music".equals(kind) ? PICK_MEDIA_MUSIC : PICK_MEDIA_VIDEOS); }
        catch (RuntimeException e) { asked = ""; answer.said(request, "NoPicker"); }
    }
    /** Android's picker is closed. `games`: the games' folders, whose rights stay as they are. */
    void picked(boolean yes, Intent data, List<String> games, Picked answer) {
        String request = asked, kind = askedKind;
        asked = "";
        if (request.isEmpty()) return;
        Uri tree = data == null ? null : data.getData();
        if (!yes || tree == null) { answer.said(request, "no"); return; }
        if (!PROVIDER.equals(tree.getAuthority()) || !DocumentsContract.isTreeUri(tree)) { answer.said(request, "Permission"); return; }
        String before = chosen(kind);
        try {
            resolver.takePersistableUriPermission(tree, Intent.FLAG_GRANT_READ_URI_PERMISSION);
            if (!prefs().edit().putString(kind, tree.toString()).commit()) { release(tree.toString(), games); answer.said(request, "Save"); return; }
        } catch (SecurityException e) { answer.said(request, "Permission"); return; }
        synchronized (indexes) { indexes.remove(kind); }
        if (!before.isEmpty() && !before.equals(tree.toString())) release(before, games);
        answer.said(request, "yes");
    }
    /** Gives back what nobody needs any more of a folder's rights. */
    void release(String tree, List<String> games) {
        int flags = giveBack(tree, games, folders());
        if (flags == 0) return;
        try { resolver.releasePersistableUriPermission(Uri.parse(tree), flags); }
        catch (SecurityException | IllegalArgumentException e) { android.util.Log.i("PocketMedia", "folder: no right left to give back"); }
    }

    // ---- reading ----

    /** Starts to read the folder of `kind`; a number for {@link #take}, or -1. */
    long list(String kind) { return jobs.begin(job -> new Jobs.Result(read(kind, job), null)); }
    long open(String kind, String storage, String rel) { return jobs.begin(job -> open(kind, storage, rel, job)); }
    String take(long job, long waitMs) throws InterruptedException { return jobs.take(job, waitMs); }
    void drop(long job) { jobs.drop(job); }

    private String read(String kind, Jobs.Job job) throws IOException, JSONException {
        String chosen = chosen(kind);
        if (chosen.isEmpty()) return "{}";
        if (!granted(chosen)) throw new Refused("Permission");
        Uri tree = Uri.parse(chosen);
        String top = DocumentsContract.getTreeDocumentId(tree);
        Index index = new Index(chosen, storage(top));
        JSONArray files = new JSONArray();
        boolean cut = false;
        int unread = 0, seen = 0, kept = 0;
        ArrayDeque<String[]> waiting = new ArrayDeque<>();
        HashSet<String> visited = new HashSet<>();
        waiting.add(new String[] {top, "", "0"});
        walk:
        while (!waiting.isEmpty()) {
            String[] folder = waiting.remove();
            if (!visited.add(folder[0])) continue;
            int depth = Integer.parseInt(folder[2]);
            job.progress();
            try (Cursor rows = query(tree, folder[0], job)) {
                while (rows.moveToNext()) {
                    if ((++seen & 255) == 0) job.progress();
                    if (seen > MAX_ENTRIES) { cut = true; break walk; }
                    String id = rows.getString(0), name = rows.getString(1), mime = rows.getString(2);
                    if (id == null || name == null || name.isEmpty() || name.indexOf('/') >= 0 || litter(name)) continue;
                    String rel = folder[1] + name;
                    if (DocumentsContract.Document.MIME_TYPE_DIR.equals(mime)) {
                        if (depth < MAX_DEPTH) waiting.add(new String[] {id, rel + "/", Integer.toString(depth + 1)}); else cut = true;
                        continue;
                    }
                    if (++kept > 2 * MAX_FILES) { cut = true; break walk; }
                    files.put(new JSONArray().put(rel).put(rows.isNull(3) ? 0 : Math.max(0, rows.getLong(3))));
                    index.documents.put(rel, id);
                }
            } catch (SecurityException e) {
                if (!granted(chosen)) throw new Refused("Permission");
                if (depth == 0) throw new Refused("Unreadable");
                unread++;
            } catch (Refused e) { throw e;
            } catch (IOException | RuntimeException e) {
                job.progress(); // given up: not a folder that can't be read
                if (depth == 0) throw new Refused("Unreadable");
                unread++;
            }
        }
        job.progress();
        synchronized (indexes) {
            // Chosen anew meanwhile: this is the old folder.
            if (!chosen.equals(chosen(kind))) throw new Refused("Busy");
            indexes.put(kind, index);
        }
        return new JSONObject().put("id", top).put("cut", cut).put("unread", unread).put("files", files).toString();
    }
    private Cursor query(Uri tree, String folder, Jobs.Job job) throws IOException {
        CancellationSignal cancel = new CancellationSignal();
        job.onStop(cancel::cancel);
        Cursor rows = resolver.query(DocumentsContract.buildChildDocumentsUriUsingTree(tree, folder),
            new String[] {DocumentsContract.Document.COLUMN_DOCUMENT_ID, DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                DocumentsContract.Document.COLUMN_MIME_TYPE, DocumentsContract.Document.COLUMN_SIZE}, null, null, null, cancel);
        if (rows == null) throw new IOException("no answer");
        return rows;
    }

    private Jobs.Result open(String kind, String storage, String rel, Jobs.Job job) throws IOException {
        Index index;
        synchronized (indexes) { index = indexes.get(kind); }
        String document = index == null || !index.storage.equals(storage) ? null : index.documents.get(rel);
        if (document == null) throw new Refused("Gone");
        CancellationSignal cancel = new CancellationSignal();
        job.onStop(cancel::cancel);
        Uri tree = Uri.parse(index.tree);
        try (AssetFileDescriptor opened = resolver.openAssetFileDescriptor(DocumentsContract.buildDocumentUriUsingTree(tree, document), "r", cancel)) {
            if (opened == null) throw new Refused("Unreadable");
            ParcelFileDescriptor whole = opened.getParcelFileDescriptor();
            StructStat stat = Os.fstat(whole.getFileDescriptor());
            if (!OsConstants.S_ISREG(stat.st_mode)) throw new Refused("Unreadable");
            Os.lseek(whole.getFileDescriptor(), 0, OsConstants.SEEK_CUR);
            long[] range = range(opened.getStartOffset(), opened.getDeclaredLength(), stat.st_size);
            int own = whole.dup().detachFd();
            return new Jobs.Result(own + "," + range[0] + "," + range[1], () -> {
                try { ParcelFileDescriptor.adoptFd(own).close(); } catch (IOException ignored) { }
            });
        } catch (SecurityException e) { throw new Refused(granted(index.tree) ? "Unreadable" : "Permission");
        } catch (ErrnoException e) { throw new Refused("Unreadable");
        } catch (FileNotFoundException e) {
            // Also said of a card that is out: the file is gone only while its folder still answers.
            job.progress();
            try (Cursor rows = query(tree, DocumentsContract.getTreeDocumentId(tree), job)) { rows.getCount(); }
            catch (IOException | RuntimeException away) { throw new Refused(granted(index.tree) ? "Unreadable" : "Permission"); }
            throw new Refused("Gone");
        }
    }
}
