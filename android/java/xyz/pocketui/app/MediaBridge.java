package xyz.pocketui.app;

import android.content.Intent;
import android.os.Binder;
import android.os.Bundle;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;
import android.os.ParcelFileDescriptor;
import android.os.RemoteException;

/**
 * Between the library ({@code :handheld}) and the player ({@code :media}), two processes. The library makes one {@link Session}
 * for a start and hands its binder to the Activity; the player says hello with a binder of its own and gets the first title.
 * Files travel as descriptors in these calls, one title at a time, never in an Activity's extras. Each side hears when the
 * other one is gone, and what comes with an old session's number is dropped.
 */
final class MediaBridge {
    static final String EXTRA = "xyz.pocketui.app.MEDIA", SID = "sid", LIBRARY = "library";
    private static final int HELLO = 1, TELL = 2, PART = 3;
    private static final int TITLE = 1, COMMAND = 2;
    /** The Activity has this long to say hello. */
    private static final long HELLO_MS = 15_000;

    private MediaBridge() {}

    /** An open file, or the part of one that is meant. */
    static final class Slice {
        final ParcelFileDescriptor fd;
        final long offset, length;
        Slice(ParcelFileDescriptor fd, long offset, long length) { this.fd = fd; this.offset = offset; this.length = length; }
        /** Takes over a descriptor the native side let go. Null for "-1". */
        static Slice of(String fd, String offset, String length) {
            int number = Integer.parseInt(fd);
            return number < 0 ? null : new Slice(ParcelFileDescriptor.adoptFd(number), Long.parseLong(offset), Long.parseLong(length));
        }
        void close() { try { fd.close(); } catch (java.io.IOException ignored) { } }
        static void write(Parcel to, Slice slice) {
            to.writeInt(slice == null ? 0 : 1);
            if (slice == null) return;
            slice.fd.writeToParcel(to, 0);
            to.writeLong(slice.offset);
            to.writeLong(slice.length);
        }
        static Slice read(Parcel from) {
            return from.readInt() == 0 ? null : new Slice(ParcelFileDescriptor.CREATOR.createFromParcel(from), from.readLong(), from.readLong());
        }
    }

    /** A title with its open files. */
    static final class Title extends MediaCore.Part {
        final Slice file, beside;
        /** The folder it is from, as Android names it. */
        final String tree;
        Title(long item, int index, boolean video, long atMs, String about, String tree, Slice file, Slice beside) {
            super(item, index, video, atMs, about);
            this.tree = tree;
            this.file = file;
            this.beside = beside;
        }
        /** Item, place in the list, "video" or not, start in ms, the library's words, then both files. */
        static Title of(String[] a, String tree) {
            Slice file = Slice.of(a[5], a[6], a[7]), beside = Slice.of(a[8], a[9], a[10]);
            return new Title(Long.parseLong(a[0]), Integer.parseInt(a[1]), "video".equals(a[2]), Long.parseLong(a[3]), a[4], tree, file, beside);
        }
        @Override void close() {
            file.close();
            if (beside != null) beside.close();
        }
        void write(Parcel to) {
            to.writeLong(item); to.writeInt(index); to.writeInt(video ? 1 : 0); to.writeLong(atMs); to.writeString(about); to.writeString(tree);
            Slice.write(to, file);
            Slice.write(to, beside);
        }
        static Title read(Parcel from) {
            long item = from.readLong();
            int index = from.readInt();
            boolean video = from.readInt() != 0;
            long at = from.readLong();
            String about = from.readString(), tree = from.readString();
            Slice file = Slice.read(from), beside = Slice.read(from);
            return file == null ? null : new Title(item, index, video, at, about, tree, file, beside);
        }
    }

    /**
     * What a player said last before its process ended itself, because Android's own player in it wouldn't: only when the
     * process is gone it is silent for certain, and only then this is told.
     */
    static final class Last {
        private String closed;
        /** True: kept for the end. */
        synchronized boolean hears(String what) {
            if (what == null || !what.startsWith("last|")) return false;
            closed = "closed|" + what.substring(5);
            return true;
        }
        /** Null: it went without a word. */
        synchronized String word() { return closed; }
    }

    /** What the library's native side hears. */
    interface Answers {
        void tell(long sid, String what);
        void part(long sid, long n, int index);
        /** The player is gone without a word. */
        void gone(long sid);
    }

    private static boolean ours() { return Binder.getCallingUid() == android.os.Process.myUid(); }

    // ---- the library's side ----

    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private static Session now;

    /** Something plays, or is about to: the library's own sound keeps quiet. */
    static synchronized boolean active() { return now != null; }

    /** Opens the player for a title. False: another one is still there, or Android opened nothing. */
    static boolean start(android.app.Activity from, Answers answers, long sid, Title first) {
        Session session;
        synchronized (MediaBridge.class) {
            if (now != null) { first.close(); return false; }
            now = session = new Session(answers, sid, first);
        }
        Bundle extra = new Bundle();
        extra.putLong(SID, sid);
        extra.putBinder(LIBRARY, session);
        from.runOnUiThread(() -> {
            try {
                from.startActivity(new Intent(from, MediaActivity.class).putExtra(EXTRA, extra).addFlags(Intent.FLAG_ACTIVITY_NO_ANIMATION));
            } catch (RuntimeException e) {
                android.util.Log.w("PocketMedia", "player: not opened", e);
                session.over(true);
            }
        });
        MAIN.postDelayed(session::unanswered, HELLO_MS);
        return true;
    }
    private static synchronized Session of(long sid) { return now != null && now.sid == sid ? now : null; }

    static void title(long sid, long n, String fault, Title title) {
        Session session = of(sid);
        if (session == null || !session.title(n, fault, title)) { if (title != null) title.close(); }
    }
    static void command(long sid, String what) {
        Session session = of(sid);
        if (session != null) session.command(what);
    }

    /** One player, from its start until it is closed or gone; exactly one of the two is said. */
    private static final class Session extends Binder implements IBinder.DeathRecipient {
        final long sid;
        private final Answers answers;
        private Title first;
        private IBinder player;
        private boolean over;
        private final Last last = new Last();
        /** Asked to end before it said hello. */
        private boolean leave;
        Session(Answers answers, long sid, Title first) { this.answers = answers; this.sid = sid; this.first = first; }

        @Override protected boolean onTransact(int code, Parcel data, Parcel reply, int flags) throws RemoteException {
            if (!ours()) throw new SecurityException("not this app");
            if (code != HELLO && code != TELL && code != PART) return super.onTransact(code, data, reply, flags);
            if (data.readLong() != sid) return true;
            if (code == HELLO) { hello(data.readStrongBinder(), reply); return true; }
            synchronized (this) { if (over || player == null) return true; }
            if (code == PART) { answers.part(sid, data.readLong(), data.readInt()); return true; }
            String what = data.readString();
            if (last.hears(what)) return true;
            if (what != null && what.startsWith("closed|")) { if (finish()) answers.tell(sid, what); }
            else answers.tell(sid, what);
            return true;
        }
        private void hello(IBinder from, Parcel reply) {
            Title title = null;
            synchronized (this) {
                if (!over && !leave && player == null && first != null && from != null) {
                    try {
                        from.linkToDeath(this, 0);
                        player = from;
                        title = first;
                        first = null;
                    } catch (RemoteException e) { android.util.Log.w("PocketMedia", "player: gone at once"); }
                }
            }
            reply.writeInt(title == null ? 0 : 1);
            if (title == null) return;
            title.write(reply);
            title.close(); // the parcel has copies of its own
        }
        private boolean finish() {
            Title left;
            synchronized (this) {
                if (over) return false;
                over = true;
                left = first;
                first = null;
                if (player != null) player.unlinkToDeath(this, 0);
            }
            if (left != null) left.close();
            synchronized (MediaBridge.class) { if (now == this) now = null; }
            return true;
        }
        void over(boolean failed) {
            if (!finish()) return;
            if (failed) answers.tell(sid, "failed|0|Playback");
            String word = last.word();
            if (word != null) answers.tell(sid, word); else answers.gone(sid);
        }
        void unanswered() {
            synchronized (this) { if (player != null) return; }
            over(true);
        }
        @Override public void binderDied() { over(false); }

        boolean title(long n, String fault, Title title) {
            Parcel data = Parcel.obtain();
            try {
                IBinder to;
                synchronized (this) { to = over ? null : player; }
                if (to == null) return false;
                data.writeLong(sid);
                data.writeLong(n);
                data.writeString(fault);
                if (title != null) title.write(data);
                to.transact(TITLE, data, null, IBinder.FLAG_ONEWAY);
                if (title != null) title.close();
                return true;
            } catch (RemoteException e) { return false; } finally { data.recycle(); }
        }
        void command(String what) {
            Parcel data = Parcel.obtain();
            try {
                IBinder to;
                synchronized (this) {
                    to = over ? null : player;
                    if (to == null && !over && "quit".equals(what)) leave = true;
                }
                if (to == null) { if (leave) over(false); return; }
                data.writeLong(sid);
                data.writeString(what);
                to.transact(COMMAND, data, null, IBinder.FLAG_ONEWAY);
            } catch (RemoteException e) { android.util.Log.i("PocketMedia", "player: gone"); } finally { data.recycle(); }
        }
    }

    // ---- the player's side ----

    /** The library as the player sees it. */
    static final class Remote implements MediaCore.Library {
        private final IBinder library;
        private final Handler control;
        final long sid;
        private MediaCore core;
        private volatile boolean deaf;

        /** Null: opened by no one who waits for it. */
        static Remote of(Intent intent, Handler control) {
            Bundle extra = intent == null ? null : intent.getBundleExtra(EXTRA);
            IBinder library = extra == null ? null : extra.getBinder(LIBRARY);
            return library == null || !library.isBinderAlive() ? null : new Remote(library, extra.getLong(SID), control);
        }
        private Remote(IBinder library, long sid, Handler control) { this.library = library; this.sid = sid; this.control = control; }

        private final IBinder.DeathRecipient death = () -> onControl(() -> core.quit());
        private void onControl(Runnable what) { control.post(() -> { if (!deaf) what.run(); }); }

        private final Binder own = new Binder() {
            @Override protected boolean onTransact(int code, Parcel data, Parcel reply, int flags) throws RemoteException {
                if (!ours()) throw new SecurityException("not this app");
                if (code != TITLE && code != COMMAND) return super.onTransact(code, data, reply, flags);
                if (data.readLong() != sid) return true;
                if (code == TITLE) {
                    long n = data.readLong();
                    String fault = data.readString();
                    Title title = fault.isEmpty() ? Title.read(data) : null;
                    if (!control.post(() -> { if (deaf) { if (title != null) title.close(); } else core.part(n, title, fault); }) && title != null) title.close();
                    return true;
                }
                String what = data.readString();
                onControl(() -> command(what));
                return true;
            }
        };
        private void command(String what) {
            switch (what) {
                case "play": core.play(); break;
                case "pause": core.stop(MediaCore.PAUSE); break;
                case "quit": core.quit(); break;
                default:
            }
        }

        /** The first title, or null when the library waits for this player no more. */
        Title hello(MediaCore core) {
            this.core = core;
            Parcel data = Parcel.obtain(), reply = Parcel.obtain();
            try {
                library.linkToDeath(death, 0);
                data.writeLong(sid);
                data.writeStrongBinder(own);
                library.transact(HELLO, data, reply, 0);
                return reply.dataSize() > 0 && reply.readInt() == 1 ? Title.read(reply) : null;
            } catch (RemoteException | RuntimeException e) {
                android.util.Log.w("PocketMedia", "library: gone", e);
                return null;
            } finally { data.recycle(); reply.recycle(); }
        }
        void leave() {
            deaf = true;
            try { library.unlinkToDeath(death, 0); } catch (java.util.NoSuchElementException ignored) { }
        }
        @Override public void tell(String what) {
            Parcel data = Parcel.obtain();
            try {
                data.writeLong(sid);
                data.writeString(what);
                // The last word has to be there before this process ends, or the library would hear of the end first.
                library.transact(TELL, data, null, what.startsWith("last|") ? 0 : IBinder.FLAG_ONEWAY);
            } catch (RemoteException e) { android.util.Log.i("PocketMedia", "library: gone"); } finally { data.recycle(); }
        }
        @Override public void part(long n, int index) {
            Parcel data = Parcel.obtain();
            try {
                data.writeLong(sid);
                data.writeLong(n);
                data.writeInt(index);
                library.transact(PART, data, null, IBinder.FLAG_ONEWAY);
            } catch (RemoteException e) { android.util.Log.i("PocketMedia", "library: gone"); } finally { data.recycle(); }
        }
    }
}
