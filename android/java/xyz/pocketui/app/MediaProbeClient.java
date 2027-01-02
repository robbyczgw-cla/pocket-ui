package xyz.pocketui.app;

import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.os.IBinder;
import android.os.Parcel;
import android.os.RemoteException;

/** Asks {@link MediaProbe} for small pictures, one at a time. One that hung is asked again only when its process is gone. */
final class MediaProbeClient {
    /** Whether the service may be asked. */
    static final class Gate {
        private boolean asked, hung;
        /** The number of the connection the last word came from. */
        private long line;
        /** A new connection may be made, or the one there is used. False: one is still being waited for, or still dying. */
        synchronized boolean enter() {
            if (asked || hung) return false;
            asked = true;
            return true;
        }
        synchronized void leave(boolean hangs) {
            asked = false;
            hung |= hangs;
        }
        synchronized long connected() { return ++line; }
        /** The process of that connection is gone for certain. */
        synchronized void died(long line) { if (line == this.line) hung = false; }
        synchronized boolean hangs() { return hung; }
    }

    /** Checks what came back before anything is made of it. */
    static boolean sound(int w, int h, byte[] pixels) {
        return w > 0 && h > 0 && w <= MediaProbe.MAX_SIDE && h <= MediaProbe.MAX_SIDE && w * h <= MediaProbe.MAX_PIXELS && pixels != null && pixels.length == w * h * 2;
    }

    private final Context app;
    private final Gate gate = new Gate();
    private final MediaFiles.Jobs jobs = new MediaFiles.Jobs(1, MediaProbe.LIMIT_MS, android.os.SystemClock::elapsedRealtime);
    private IBinder service;
    private Connection connection;

    MediaProbeClient(Context app) { this.app = app.getApplicationContext(); }

    long begin(MediaBridge.Slice file) {
        long job = jobs.begin(j -> new MediaFiles.Jobs.Result(ask(file), null), file::close);
        if (job < 0) file.close();
        return job;
    }
    String take(long job, long waitMs) throws InterruptedException { return jobs.take(job, waitMs); }
    void drop(long job) { jobs.drop(job); }

    private final class Connection implements ServiceConnection {
        private long line;
        @Override public void onServiceConnected(ComponentName name, IBinder binder) {
            synchronized (MediaProbeClient.this) {
                if (connection != this) return;
                line = gate.connected();
                try {
                    binder.linkToDeath(() -> gone(line), 0);
                    service = binder;
                } catch (RemoteException e) { gone(line); }
                MediaProbeClient.this.notifyAll();
            }
        }
        @Override public void onServiceDisconnected(ComponentName name) { gone(line); }
    }
    private void gone(long line) {
        gate.died(line);
        synchronized (this) {
            if (connection == null || connection.line != line) return;
            unbind();
        }
    }
    private void unbind() {
        try { app.unbindService(connection); } catch (IllegalArgumentException ignored) { }
        connection = null;
        service = null;
    }

    private synchronized IBinder service() throws InterruptedException {
        if (connection == null) {
            connection = new Connection();
            if (!app.bindService(new Intent(app, MediaProbe.class), connection, Context.BIND_AUTO_CREATE)) { unbind(); return null; }
        }
        long until = android.os.SystemClock.elapsedRealtime() + MediaProbe.LIMIT_MS / 2;
        for (long left; service == null && connection != null && (left = until - android.os.SystemClock.elapsedRealtime()) > 0; ) wait(left);
        return service;
    }

    /** `width,height,pixels` or "" for no picture. */
    private String ask(MediaBridge.Slice file) throws MediaFiles.Refused {
        if (!gate.enter()) { file.close(); throw new MediaFiles.Refused("Busy"); }
        boolean hangs = false;
        long began = android.os.SystemClock.elapsedRealtime();
        Parcel data = Parcel.obtain(), reply = Parcel.obtain();
        try {
            IBinder to = service();
            if (to == null) throw new MediaFiles.Refused("Busy");
            file.fd.writeToParcel(data, 0);
            data.writeLong(file.offset);
            data.writeLong(file.length);
            began = android.os.SystemClock.elapsedRealtime();
            if (!to.transact(MediaProbe.PICTURE, data, reply, 0) || reply.readInt() == 0) return "";
            int w = reply.readInt(), h = reply.readInt();
            byte[] pixels = reply.createByteArray();
            return sound(w, h, pixels) ? w + "," + h + "," + android.util.Base64.encodeToString(pixels, android.util.Base64.NO_WRAP) : "";
        } catch (RemoteException e) {
            // Its decoder fell over this picture, or hung and was ended: another try would do the same.
            hangs = android.os.SystemClock.elapsedRealtime() - began >= MediaProbe.LIMIT_MS;
            return "";
        } catch (InterruptedException e) { throw new MediaFiles.Refused("Busy");
        } finally {
            gate.leave(hangs && alive());
            data.recycle();
            reply.recycle();
            file.close();
        }
    }
    private synchronized boolean alive() { return service != null && service.isBinderAlive(); }
}
