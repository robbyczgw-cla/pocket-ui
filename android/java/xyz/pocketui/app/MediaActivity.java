package xyz.pocketui.app;

import android.app.Activity;
import android.opengl.GLSurfaceView;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.WindowManager;
import java.lang.ref.WeakReference;

/**
 * Pocket Media's player on the screen, in a process of its own ({@code :media}): the window, the keys and the fingers. What
 * plays is {@link MediaCore}'s; the page over the film and the drawing are the native library's (android/handheld/media.rs,
 * media_gl.rs), which this process loads without ever starting its event loop.
 */
public final class MediaActivity extends Activity {
    static { System.loadLibrary("pocket_handheld"); }

    /** What the native side asks for by name; the app's folder and its screen, no Activity. */
    public static final class Place {
        private final String data;
        private volatile String density;
        Place(String data, String density) { this.data = data; this.density = density; }
        public String dataPath() { return data; }
        public String displayDensity() { return density; }
    }

    private static native void nativeSetup(Place place, String language, boolean television);
    private static native long nativeOpen();
    private static native void nativeClose(long page);
    private static native void nativeTake(long page, long item, String about, int beside, long offset, long length);
    private static native boolean nativeResumes(long page);
    private static native void nativeState(long page, int phase, long posMs, long atNs, long durMs, int audio, int sub);
    private static native long[] nativeTracks(long page, String lines, int audio);
    private static native void nativeWords(long page, String shown);
    private static native void nativeNote(long page, int what);
    private static native long[] nativeEnded(long page);
    private static native long[] nativeTick(long page, long ms);
    /** {@code action} 0 up, 1 down, 2 held. */
    private static native long[] nativeKey(long page, int code, int action);
    private static native long[] nativeTouch(long page, int action, int finger, float x, float y);
    private static native boolean nativeChanged(long page);
    private static native void nativeStore(long page, long item, long posMs, long durMs, int why);
    /** Waits for the card. */
    private static native boolean nativeFinish(long page);
    private static native void nativeDisplay();
    static native void nativeGlMade(long page);
    static native int nativeGlTexture(long page);
    static native void nativeGlUntexture(long page, int name);
    static native boolean nativeGlDraw(long page, int w, int h, float[] matrix, int filmW, int filmH);
    static native void nativeGlStill(long page);

    private static final long TICK_MS = 100;

    private final Handler control = new Handler(Looper.getMainLooper());
    private final StickKeys sticks = new StickKeys();
    private final BackDedupe backDedupe = new BackDedupe();
    private Place place;
    private long page;
    private GLSurfaceView view;
    private MediaBridge.Remote library;
    private MediaFocus focus;
    private MediaCore core;
    private boolean left, gone;

    /** The page and the journal behind the native side's handle. */
    private static final class Native implements MediaCore.Page, MediaCore.Journal, MediaSurface.Draw {
        final long page;
        final Handler control;
        MediaCore core;
        Native(long page, Handler control) { this.page = page; this.control = control; }
        @Override public void take(MediaCore.Part part) {
            MediaBridge.Slice beside = ((MediaBridge.Title) part).beside;
            int fd = -1;
            try { if (beside != null) fd = beside.fd.dup().detachFd(); } catch (java.io.IOException e) { android.util.Log.w("PocketMedia", "subtitles: not opened"); }
            nativeTake(page, part.item, part.about, fd, beside == null ? 0 : beside.offset, beside == null ? 0 : beside.length);
        }
        @Override public void state(int phase, long posMs, long atNs, long durMs, int audio, int sub) { nativeState(page, phase, posMs, atNs, durMs, audio, sub); }
        @Override public long[] tracks(String lines, int audio) { return nativeTracks(page, lines, audio); }
        @Override public void words(String shown) { nativeWords(page, shown); }
        @Override public void note(int what) { nativeNote(page, what); }
        @Override public long[] ended() { return nativeEnded(page); }
        @Override public long[] tick(long ms) { return nativeTick(page, ms); }
        @Override public boolean resumes() { return nativeResumes(page); }
        @Override public void store(long item, long posMs, long durMs, int why) { nativeStore(page, item, posMs, durMs, why); }
        @Override public void finish() {
            new Thread(() -> {
                boolean durable = nativeFinish(page);
                control.post(() -> core.finished(durable));
            }, "media-journal-end").start();
        }
        @Override public void made() { nativeGlMade(page); }
        @Override public int texture() { return nativeGlTexture(page); }
        @Override public void untexture(int name) { nativeGlUntexture(page, name); }
        @Override public boolean draw(int w, int h, float[] matrix, int filmW, int filmH) { return nativeGlDraw(page, w, h, matrix, filmW, filmH); }
        @Override public void still() { nativeGlStill(page); }
    }

    /** What the core needs of the house it is in. It doesn't hold the Activity. */
    private static final class Home implements MediaCore.House {
        private final java.util.concurrent.ExecutorService asks = java.util.concurrent.Executors.newSingleThreadExecutor();
        private final java.util.concurrent.atomic.AtomicBoolean asking = new java.util.concurrent.atomic.AtomicBoolean();
        private final WeakReference<MediaActivity> activity;
        Home(MediaActivity activity) { this.activity = new WeakReference<>(activity); }
        @Override public long ms() { return SystemClock.uptimeMillis(); }
        @Override public long nanos() { return System.nanoTime(); }
        @Override public void left() {
            asks.shutdown();
            MediaActivity a = activity.get();
            if (a != null) a.leave();
        }
        @Override public void end() {
            left();
            android.util.Log.w("PocketMedia", "player: hangs, its process ends");
            android.os.Process.killProcess(android.os.Process.myPid());
        }
        /** Not on the main thread, and one question at a time. */
        @Override public void mayRead(MediaCore.Part part) {
            MediaActivity a = activity.get();
            if (a == null || !asking.compareAndSet(false, true)) return;
            final android.content.ContentResolver resolver = a.getApplicationContext().getContentResolver();
            final MediaCore core = a.core;
            final Handler control = a.control;
            asks.execute(() -> {
                try {
                    if (!MediaFiles.granted(resolver, ((MediaBridge.Title) part).tree)) control.post(() -> core.denied(part));
                } catch (RuntimeException e) { android.util.Log.w("PocketMedia", "folder: Android doesn't say whether it may be read"); }
                finally { asking.set(false); }
            });
        }
        @Override public boolean screenOn() {
            MediaActivity a = activity.get();
            return a != null && ((android.os.PowerManager) a.getSystemService(android.content.Context.POWER_SERVICE)).isInteractive();
        }
        @Override public String outputs() {
            MediaActivity a = activity.get();
            return a != null && a.focus != null ? a.focus.outputs() : "";
        }
        @Override public void awake(boolean on) {
            MediaActivity a = activity.get();
            if (a == null) return;
            if (on) a.getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            else a.getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        }
    }

    @Override protected void onCreate(Bundle saved) {
        ShippedFonts.install(this);
        super.onCreate(saved);
        library = saved == null ? MediaBridge.Remote.of(getIntent(), control) : null;
        // Made again by Android after its process ended, or by nobody: there is nothing to play, and nobody waits.
        if (library == null) { leave(); return; }
        place = new Place(getFilesDir().getAbsolutePath(), PocketBase.displayDensityOf(this));
        boolean television = Tv.isTelevision(this);
        nativeSetup(place, java.util.Locale.getDefault().getLanguage(), television);
        page = nativeOpen();
        setVolumeControlStream(android.media.AudioManager.STREAM_MUSIC);
        WindowManager.LayoutParams attrs = getWindow().getAttributes();
        if (android.os.Build.VERSION.SDK_INT >= 28) attrs.layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_NEVER;
        getWindow().setAttributes(attrs);
        if (android.os.Build.VERSION.SDK_INT >= 30) getWindow().setDecorFitsSystemWindows(false);

        Native side = new Native(page, control);
        view = new GLSurfaceView(this);
        MediaSurface screen = new MediaSurface(view, control, side);
        focus = new MediaFocus(getApplicationContext(), control);
        MediaCore[] made = new MediaCore[1];
        made[0] = core = new MediaCore((pg, part, audio, permits) -> MediaPlayerLoop.make(made[0], screen, control, pg, (MediaBridge.Title) part, audio, permits),
            focus, screen, side, side, library, new Home(this));
        side.core = core;
        screen.use(core);
        focus.watch(core);
        view.setFocusable(true);
        view.setOnTouchListener((v, event) -> touched(event));
        setContentView(view);
        view.requestFocus();
        if (android.os.Build.VERSION.SDK_INT >= 34) PocketBase.BackCallback34.register(this, backDedupe, this::backAsked);
        else if (android.os.Build.VERSION.SDK_INT >= 33) getOnBackInvokedDispatcher().registerOnBackInvokedCallback(android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT, this::backAsked);
        immersive();

        MediaBridge.Title first = library.hello(core);
        if (first == null) { leave(); return; }
        core.begin(first);
        control.postDelayed(tick, TICK_MS);
    }

    private final Runnable tick = new Runnable() { @Override public void run() {
        if (left) return;
        core.tick();
        if (nativeChanged(page)) view.requestRender();
        control.postDelayed(this, TICK_MS);
    } };

    @SuppressWarnings("deprecation") private void immersive() {
        if (android.os.Build.VERSION.SDK_INT >= 30) {
            android.view.WindowInsetsController bars = getWindow().getInsetsController();
            if (bars == null) return;
            bars.setSystemBarsBehavior(android.view.WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
            bars.hide(android.view.WindowInsets.Type.systemBars());
            return;
        }
        getWindow().getDecorView().setSystemUiVisibility(android.view.View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY | android.view.View.SYSTEM_UI_FLAG_FULLSCREEN
            | android.view.View.SYSTEM_UI_FLAG_HIDE_NAVIGATION | android.view.View.SYSTEM_UI_FLAG_LAYOUT_STABLE
            | android.view.View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN | android.view.View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
    }
    @Override public void onWindowFocusChanged(boolean on) { super.onWindowFocusChanged(on); if (on) immersive(); }

    /** The end, once: the view goes and the library is in front again. */
    private void leave() {
        if (left) return;
        left = true;
        control.removeCallbacks(tick);
        if (library != null) library.leave();
        if (focus != null) focus.rest();
        finish();
        overridePendingTransition(0, 0);
        free();
    }
    /** The native page goes when both the player and the window are through with it. A later word to it is not heard. */
    private void free() {
        if (left && gone && page != 0) control.post(() -> nativeClose(page));
    }

    // ---- keys and fingers ----

    private void backAsked() {
        if (backDedupe.launcherCallback(SystemClock.uptimeMillis())) key(KeyEvent.KEYCODE_BACK, 1);
    }
    private void key(int code, int action) { if (!left && page != 0) core.act(nativeKey(page, code, action)); }

    @Override public boolean dispatchKeyEvent(KeyEvent event) {
        int code = event.getKeyCode();
        // The volume stays Android's, with Android's own bar.
        if (code == KeyEvent.KEYCODE_VOLUME_UP || code == KeyEvent.KEYCODE_VOLUME_DOWN || code == KeyEvent.KEYCODE_VOLUME_MUTE) return super.dispatchKeyEvent(event);
        boolean down = event.getAction() == KeyEvent.ACTION_DOWN;
        if (event.getAction() != KeyEvent.ACTION_DOWN && event.getAction() != KeyEvent.ACTION_UP) return super.dispatchKeyEvent(event);
        if (code == KeyEvent.KEYCODE_BACK) {
            if (backDedupe.launcherKey(SystemClock.uptimeMillis(), down, event.getRepeatCount(), event.isCanceled())) key(code, 1);
            return true;
        }
        if (!sticks.key(event.getDeviceId(), code, down)) return true;
        key(code, !down ? 0 : event.getRepeatCount() == 0 ? 1 : 2);
        return true;
    }

    private int heldKey;
    /** A stick or hat makes no repeats of its own. */
    private final Runnable repeat = new Runnable() { @Override public void run() {
        if (heldKey == 0) return;
        key(heldKey, 2);
        control.postDelayed(this, 120);
    } };
    @Override public boolean onGenericMotionEvent(MotionEvent event) {
        if ((event.getSource() & InputDevice.SOURCE_JOYSTICK) == 0 || event.getAction() != MotionEvent.ACTION_MOVE) return super.onGenericMotionEvent(event);
        int next = StickKeys.direction(event.getAxisValue(MotionEvent.AXIS_HAT_X), event.getAxisValue(MotionEvent.AXIS_HAT_Y), event.getAxisValue(MotionEvent.AXIS_X), event.getAxisValue(MotionEvent.AXIS_Y));
        moved(sticks.update(event.getDeviceId(), next));
        return true;
    }
    private void moved(StickKeys.Key[] keys) {
        for (StickKeys.Key k : keys) {
            key(k.code, k.down ? 1 : 0);
            heldKey = k.down ? k.code : 0;
            control.removeCallbacks(repeat);
            if (k.down) control.postDelayed(repeat, 400);
        }
    }
    private boolean touched(MotionEvent event) {
        int action = event.getActionMasked(), at = event.getActionIndex();
        int kind = action == MotionEvent.ACTION_DOWN || action == MotionEvent.ACTION_POINTER_DOWN ? 0 : action == MotionEvent.ACTION_MOVE ? 1
            : action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_POINTER_UP ? 2 : action == MotionEvent.ACTION_CANCEL ? 3 : -1;
        if (kind < 0 || left || page == 0) return true;
        if (kind != 1) { core.act(nativeTouch(page, kind, event.getPointerId(at), event.getX(at), event.getY(at))); return true; }
        for (int i = 0; i < event.getPointerCount(); i++) core.act(nativeTouch(page, 1, event.getPointerId(i), event.getX(i), event.getY(i)));
        return true;
    }

    // ---- Android's own comings and goings ----

    @Override public void onConfigurationChanged(android.content.res.Configuration config) {
        super.onConfigurationChanged(config);
        if (place == null) return;
        place.density = PocketBase.displayDensityOf(this);
        nativeDisplay();
        view.requestRender();
    }
    @Override protected void onResume() {
        super.onResume();
        if (view == null) return;
        view.onResume();
        core.front(true);
    }
    @Override protected void onPause() {
        if (view != null) {
            moved(sticks.releaseAll());
            core.front(false);
            view.onPause();
        }
        super.onPause();
    }
    @Override protected void onDestroy() {
        // Taken down from outside, by the library's own icon for one: what plays ends and saves as after BACK.
        if (core != null && !left) core.quit();
        gone = true;
        free();
        super.onDestroy();
    }
}
