package xyz.pocketui.app;

import android.app.Service;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.os.Binder;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.IBinder;
import android.os.Parcel;
import android.os.ParcelFileDescriptor;
import android.system.Os;
import java.io.FileDescriptor;
import java.nio.ByteBuffer;

/**
 * Makes a small picture of a poster or a cover, in an isolated process without any of the app's rights: a picture from a card
 * is a stranger's file, and a decoder that falls over it takes nothing of the app along. It gets one open file and gives back
 * pixels. When a decoder hangs, the process ends itself.
 */
public final class MediaProbe extends Service {
    static final int PICTURE = 1;
    static final long LIMIT_MS = 8_000;
    static final int MAX_BYTES = 20 << 20, MAX_SIDE = 320, MAX_PIXELS = 57_600;
    static final long MAX_SOURCE_PIXELS = 40_000_000;

    /** How large the small picture gets: whole, never larger than it is. Null: not a size to decode. */
    static int[] fit(int w, int h) {
        if (w <= 0 || h <= 0 || (long) w * h > MAX_SOURCE_PIXELS) return null;
        double by = Math.min(1, Math.min(Math.min((double) MAX_SIDE / w, (double) MAX_SIDE / h), Math.sqrt((double) MAX_PIXELS / ((double) w * h))));
        return new int[] {Math.max(1, (int) (w * by)), Math.max(1, (int) (h * by))};
    }
    /** Read this many times smaller at once, still at least as large as wanted. */
    static int sample(int w, int h, int[] to) {
        int by = 1;
        while (w / (by * 2) >= to[0] && h / (by * 2) >= to[1]) by *= 2;
        return by;
    }

    private Handler watch;

    @Override public void onCreate() {
        super.onCreate();
        HandlerThread thread = new HandlerThread("probe-watch");
        thread.start();
        watch = new Handler(thread.getLooper());
    }

    private final Binder binder = new Binder() {
        @Override protected synchronized boolean onTransact(int code, Parcel data, Parcel reply, int flags) throws android.os.RemoteException {
            if (code != PICTURE) return super.onTransact(code, data, reply, flags);
            Runnable end = () -> android.os.Process.killProcess(android.os.Process.myPid());
            watch.postDelayed(end, LIMIT_MS);
            Bitmap made = null;
            try (ParcelFileDescriptor file = ParcelFileDescriptor.CREATOR.createFromParcel(data)) {
                made = decode(read(file.getFileDescriptor(), data.readLong(), data.readLong()));
            } catch (Exception | OutOfMemoryError e) {
                android.util.Log.i("PocketMedia", "probe: no picture");
            } finally { watch.removeCallbacks(end); }
            reply.writeInt(made == null ? 0 : 1);
            if (made == null) return true;
            ByteBuffer pixels = ByteBuffer.allocate(made.getWidth() * made.getHeight() * 2);
            made.copyPixelsToBuffer(pixels);
            reply.writeInt(made.getWidth());
            reply.writeInt(made.getHeight());
            reply.writeByteArray(pixels.array());
            made.recycle();
            return true;
        }
    };
    @Override public IBinder onBind(Intent intent) { return binder; }

    /** The file's part, and not a byte around it. */
    private static byte[] read(FileDescriptor file, long offset, long length) throws Exception {
        if (offset < 0 || length <= 0 || length > MAX_BYTES) throw new java.io.IOException("size");
        byte[] all = new byte[(int) length];
        for (int at = 0; at < all.length; ) {
            int n = Os.pread(file, all, at, all.length - at, offset + at);
            if (n <= 0) throw new java.io.IOException("short");
            at += n;
        }
        return all;
    }

    private static Bitmap decode(byte[] bytes) {
        BitmapFactory.Options options = new BitmapFactory.Options();
        options.inJustDecodeBounds = true;
        BitmapFactory.decodeByteArray(bytes, 0, bytes.length, options);
        int[] to = fit(options.outWidth, options.outHeight);
        if (to == null) return null;
        options.inJustDecodeBounds = false;
        options.inSampleSize = sample(options.outWidth, options.outHeight, to);
        options.inPreferredConfig = Bitmap.Config.ARGB_8888;
        Bitmap large = BitmapFactory.decodeByteArray(bytes, 0, bytes.length, options);
        if (large == null) return null;
        Bitmap small = Bitmap.createScaledBitmap(large, to[0], to[1], true);
        Bitmap out = Bitmap.createBitmap(to[0], to[1], Bitmap.Config.RGB_565);
        new android.graphics.Canvas(out).drawBitmap(small, 0, 0, null);
        if (small != large) small.recycle();
        large.recycle();
        // Its rows can be longer than the picture is wide; the pixels go out without that.
        return out.getRowBytes() == to[0] * 2 ? out : packed(out);
    }
    private static Bitmap packed(Bitmap wide) {
        // An even width always has whole rows.
        Bitmap even = Bitmap.createBitmap(Math.max(2, wide.getWidth() & ~1), wide.getHeight(), Bitmap.Config.RGB_565);
        new android.graphics.Canvas(even).drawBitmap(wide, 0, 0, null);
        wide.recycle();
        return even;
    }
}
