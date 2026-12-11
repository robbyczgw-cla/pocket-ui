package xyz.pocketui.app;

import android.content.Intent;
import android.hardware.display.DisplayManager;
import android.view.Display;
import android.view.MotionEvent;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.View;
import android.view.WindowManager;

/** The handheld view's second display (docs/ANDROID-DUAL-SCREEN.md): lists Android's displays for the view
 *  (`nativeDisplays`, at the start and on every change) and shows the console deck there in a Presentation when the view
 *  asks (`show`). The deck never takes the focus: the pad stays with the shelf (FLAG_NOT_FOCUSABLE; touches still come,
 *  `nativeTouch`). Which display and whether at all is decided in Rust (`pocket_ui::second_display`); this class only does
 *  what it is told, on the UI thread.
 *
 *  A game takes both displays: `handOff` dismisses the deck right before the game's Activity starts and names the display
 *  for it. The view going to the background dismisses it too (`stop`); its start lists the displays again and the view
 *  asks for the deck again. The natives are in libpocket_handheld (android/handheld/app_android_second.rs), loaded by
 *  HandheldActivity before this class is used. */
final class SecondDisplay implements DisplayManager.DisplayListener {
    private static final String TAG = "PocketHandheld";
    /** QA: `adb shell setprop debug.pocketui.second builtin-below` makes the second display count as a built-in panel below
     *  the shelf (an emulator's or an overlay display standing in for a dual-screen handheld); `builtin-above` above. */
    private static final String FORCE_PROP = "debug.pocketui.second";

    static native void nativeDisplays(String table, String make, String model, String force, int ownDisplay);
    static native void nativeSurface(android.view.Surface surface, int w, int h);
    static native void nativeSurfaceGone();
    static native void nativeTouch(int action, float x, float y);
    static native void nativeFocusLost(boolean resumed, boolean deck);

    private final android.app.Activity activity;
    private final DisplayManager displays;
    private final android.os.Handler ui = new android.os.Handler(android.os.Looper.getMainLooper());
    /** The deck's Presentation, while shown. */
    private Deck deck;
    /** The display the view wants the deck on (-1: none), kept while the view is in the background. */
    private int wanted = -1;
    /** The display the next game opens on (-1: where Android puts it). */
    private volatile int gameDisplay = -1;
    /** Our player's lower display for the next game (-1: none), its mode and the paused deck's file (`player`). */
    private volatile int playerDisplay = -1;
    private volatile String playerMode = "", playerPicture = "";
    /** Our player is taking the display over: the deck (faded to black by now) stays until the view stops, so nothing of
     *  Android's shows there between the two. */
    private boolean keepForPlayer;
    private boolean started;
    private String lastTable = "";
    private int lastOwnDisplay = -1;
    /** Presentations Android took away by itself (its display's size changed) that were shown again, in a row. */
    private int reshown;
    /** The view is resumed, and its window is the one that gets the pad's keys (`onTopResumedActivityChanged`). */
    private boolean resumed, top = true;

    SecondDisplay(android.app.Activity activity) {
        this.activity = activity;
        this.displays = (DisplayManager) activity.getSystemService(android.content.Context.DISPLAY_SERVICE);
    }

    /** The view is in front (onStart): listen, and list the displays now. */
    void start() {
        if (displays == null || started) return;
        started = true;
        displays.registerDisplayListener(this, ui);
        report(true);
    }

    /** The view went to the background (onStop): the deck goes, the emulator or the home screen has every display. */
    void stop() {
        if (displays == null || !started) return;
        started = false;
        keepForPlayer = false;
        displays.unregisterDisplayListener(this);
        dismiss("the view went to the background");
    }

    /** The id of the display `activity` itself is currently hosted on, or -1 if Android does not report one. */
    @SuppressWarnings("deprecation")
    static int ownDisplayId(android.app.Activity activity) {
        if (activity == null) return -1;
        Display d = android.os.Build.VERSION.SDK_INT >= 30 ? activity.getDisplay() : null;
        if (d == null) {
            WindowManager wm = activity.getWindowManager();
            if (wm != null) d = wm.getDefaultDisplay();
        }
        return d == null ? -1 : d.getDisplayId();
    }

    /** The view was resumed or paused (a game, a dialog or Android's Home in front of it pauses it). */
    void resumed(boolean on) {
        resumed = on;
        if (on) {
            top = true;
            if (started && ownDisplayId(activity) != lastOwnDisplay) report(false);
        }
    }

    /** The view's window got or lost the pad's keys. Lost while it stays resumed: another display's window took them (a
     *  launcher Android starts on a display that was just plugged in, a maker's lower-screen app). The view decides
     *  whether the shelf takes them back (`second_display::reclaim`), a moment later so a game starting is in front by then. */
    void topResumed(boolean on) {
        top = on;
        if (!on) ui.postDelayed(this::focusCheck, 300);
    }

    private void focusCheck() {
        if (!started || top) return;
        Deck d = deck;
        try { nativeFocusLost(resumed, d != null && d.isShowing()); }
        catch (Throwable e) { android.util.Log.w(TAG, "second display: focus", e); }
    }

    /** The shelf takes the pad's keys back (the view decided, `second_display::reclaim`): its task to the front, which makes
     *  its display the focused one again. "" or why not. */
    String reclaim() {
        ui.post(() -> {
            if (!started || top || !resumed) return;
            try {
                android.app.ActivityManager am = activity.getSystemService(android.app.ActivityManager.class);
                if (am != null) am.moveTaskToFront(activity.getTaskId(), 0);
                android.util.Log.i(TAG, "second display: the shelf took the pad's focus back");
            } catch (RuntimeException e) { // SecurityException without REORDER_TASKS
                android.util.Log.w(TAG, "second display: focus not taken back", e);
            }
        });
        return "";
    }

    @Override public void onDisplayAdded(int id) { report(false); }
    @Override public void onDisplayChanged(int id) { report(false); }
    @Override public void onDisplayRemoved(int id) {
        if (deck != null && deck.getDisplay().getDisplayId() == id) dismiss("its display went");
        report(false);
    }

    /** One line per display: id, name, width, height, flags, type, state, xdpi, ydpi, densityDpi (`second_display::parse`;
     *  the deck's type is sized in its own panel's millimetres). Sent when it changed
     *  (Android reports some displays' changes many times a second), or always with `always`. */
    private void report(boolean always) {
        StringBuilder table = new StringBuilder();
        for (Display d : displays.getDisplays()) {
            android.graphics.Point size = new android.graphics.Point();
            d.getRealSize(size);
            String name = String.valueOf(d.getName()).replace('\t', ' ').replace('\n', ' ');
            android.util.DisplayMetrics m = new android.util.DisplayMetrics();
            d.getRealMetrics(m);
            table.append(d.getDisplayId()).append('\t').append(name).append('\t').append(size.x).append('\t').append(size.y)
                .append('\t').append(d.getFlags()).append('\t').append(typeOf(d)).append('\t').append(d.getState())
                .append('\t').append(m.xdpi).append('\t').append(m.ydpi).append('\t').append(m.densityDpi).append('\n');
        }
        int own = ownDisplayId(activity);
        if (deck != null && !DisplayGuard.canPresentOn(own, deck.getDisplay().getDisplayId())) {
            dismiss("the view moved onto the deck's display");
        }
        String t = table.toString();
        if (!always && t.equals(lastTable) && own == lastOwnDisplay) return;
        lastTable = t;
        lastOwnDisplay = own;
        try { nativeDisplays(t, android.os.Build.MANUFACTURER, android.os.Build.MODEL, prop(FORCE_PROP), own); }
        catch (Throwable e) { android.util.Log.w(TAG, "second display: not reported", e); }
    }

    /** `Display.getType()` (internal 1, external 2, Wi-Fi 3, overlay 4, virtual 5): not public API, so -1 when Android
     *  doesn't let it be read. */
    private static int typeOf(Display d) {
        try { return (Integer) Display.class.getMethod("getType").invoke(d); }
        catch (Throwable e) { return -1; }
    }

    private static String prop(String name) {
        try { return String.valueOf(Class.forName("android.os.SystemProperties").getMethod("get", String.class).invoke(null, name)); }
        catch (Throwable e) { return ""; }
    }

    /** The view wants the deck on display `id` (`app_android_second`). "" or why not. */
    String show(int id) {
        ui.post(() -> {
            wanted = id;
            reshown = 0;
            open();
        });
        return "";
    }

    /** The view wants no deck (no second display, switched off, a game). While our player takes the display over, the
     *  deck stays black until the view stops (`handOff`). */
    String hide() {
        ui.post(() -> {
            wanted = -1;
            if (keepForPlayer) return;
            dismiss("the view asked");
        });
        return "";
    }

    /** The display the next game opens on (-1: where Android puts it). */
    String game(int id) {
        gameDisplay = id;
        return "";
    }

    /** Our player's lower display for the next game of ours (-1: none), its mode and the paused deck's file. */
    String player(int id, String mode, String picture) {
        playerPicture = picture == null ? "" : picture;
        playerMode = mode == null ? "" : mode;
        playerDisplay = id;
        return "";
    }

    private void open() {
        if (!started || wanted < 0) return;
        int own = ownDisplayId(activity);
        if (!DisplayGuard.canPresentOn(own, wanted)) {
            android.util.Log.w(TAG, "second display: refusing to open deck on activity's own display " + wanted);
            dismiss("same display as the view");
            return;
        }
        if (deck != null && deck.getDisplay().getDisplayId() == wanted && deck.isShowing()) return;
        dismiss("another display");
        Display d = displays.getDisplay(wanted);
        if (d == null) { android.util.Log.w(TAG, "second display: display " + wanted + " is gone"); return; }
        Deck made = new Deck(activity, d);
        made.setOnDismissListener(x -> {
            if (deck != made) return;
            deck = null;
            // Android ends a Presentation when its display's size changes: shown again (a few times at most), if still wanted.
            if (started && wanted >= 0 && reshown++ < 3) ui.post(this::open);
        });
        try {
            made.show();
            deck = made;
            android.util.Log.i(TAG, "second display: the deck is on display " + wanted + " (" + d.getName() + ")");
            // A display plugged in just now gets a launcher of Android's, which may have taken the pad's keys before the
            // deck covered it.
            ui.postDelayed(this::focusCheck, 400);
        } catch (RuntimeException e) { // WindowManager.InvalidDisplayException among them
            android.util.Log.w(TAG, "second display: the deck couldn't open on display " + wanted, e);
        }
    }

    private void dismiss(String why) {
        Deck d = deck;
        if (d == null) return;
        deck = null;
        try { d.dismiss(); android.util.Log.i(TAG, "second display: deck dismissed, " + why); }
        catch (RuntimeException e) { android.util.Log.w(TAG, "second display: dismiss", e); }
    }

    /** Right before a game's Activity starts (UI thread): the deck goes so the emulator has both displays, and the game's
     *  launch options name its display when the view chose one (`second_display::Plan::game`). A display Android doesn't
     *  allow, or an Activity that would join this view's task (it can't be on another display), opens where Android puts it. */
    android.os.Bundle handOff(Intent intent) {
        // Our player takes the lower display over (PlayerSecond): told which, and the deck stays black under it until the
        // view stops, or a few seconds when the player never comes.
        int lower = playerDisplay;
        int own = ownDisplayId(activity);
        boolean ours = intent.getComponent() != null && PlayerActivity.class.getName().equals(intent.getComponent().getClassName());
        if (ours && DisplayGuard.canPresentOn(own, lower) && displays != null && displays.getDisplay(lower) != null) {
            intent.putExtra(PlayerSecond.DISPLAY, lower).putExtra(PlayerSecond.MODE, playerMode).putExtra(PlayerSecond.PICTURE, playerPicture);
            keepForPlayer = deck != null;
            ui.postDelayed(() -> {
                if (!keepForPlayer) return;
                keepForPlayer = false;
                if (wanted < 0) dismiss("the player didn't take the display over");
            }, 5000);
        } else {
            dismiss("a game starts");
        }
        int id = gameDisplay;
        if (id < 0 || displays == null || displays.getDisplay(id) == null) return null;
        if ((intent.getFlags() & Intent.FLAG_ACTIVITY_NEW_TASK) == 0) {
            android.util.Log.i(TAG, "second display: the game opens in this view's task, on its display");
            return null;
        }
        if (android.os.Build.VERSION.SDK_INT >= 29) {
            android.app.ActivityManager am = activity.getSystemService(android.app.ActivityManager.class);
            if (am == null || !am.isActivityStartAllowedOnDisplay(activity, id, intent)) {
                android.util.Log.i(TAG, "second display: Android doesn't allow the game on display " + id);
                return null;
            }
        }
        android.util.Log.i(TAG, "second display: the game opens on display " + id);
        return android.app.ActivityOptions.makeBasic().setLaunchDisplayId(id).toBundle();
    }

    /** The deck's window: one SurfaceView, black behind it, never focusable, no system bars. */
    private static final class Deck extends android.app.Presentation implements SurfaceHolder.Callback, View.OnTouchListener {
        Deck(android.content.Context outer, Display display) {
            super(outer, display);
            // The pad's keys stay with the shelf's window; touches on this one still come (not FLAG_NOT_TOUCHABLE).
            getWindow().addFlags(WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE | WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN);
            getWindow().setBackgroundDrawable(new android.graphics.drawable.ColorDrawable(android.graphics.Color.BLACK));
            setCancelable(false);
        }

        @Override protected void onCreate(android.os.Bundle saved) {
            super.onCreate(saved);
            SurfaceView view = new SurfaceView(getContext());
            view.getHolder().addCallback(this);
            view.setOnTouchListener(this);
            setContentView(view);
            hideBars(view);
        }

        private void hideBars(View view) {
            if (android.os.Build.VERSION.SDK_INT >= 30) {
                android.view.WindowInsetsController c = getWindow().getInsetsController();
                if (c != null) {
                    c.hide(android.view.WindowInsets.Type.systemBars());
                    c.setSystemBarsBehavior(android.view.WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                }
            } else {
                view.setSystemUiVisibility(View.SYSTEM_UI_FLAG_FULLSCREEN | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                    | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY | View.SYSTEM_UI_FLAG_LAYOUT_STABLE);
            }
        }

        @Override public void surfaceCreated(SurfaceHolder holder) {}
        @Override public void surfaceChanged(SurfaceHolder holder, int format, int w, int h) {
            try { nativeSurface(holder.getSurface(), w, h); } catch (Throwable e) { android.util.Log.w(TAG, "second display: surface", e); }
        }
        @Override public void surfaceDestroyed(SurfaceHolder holder) {
            // Returns once a frame being painted into it has ended: nothing paints into it afterwards.
            try { nativeSurfaceGone(); } catch (Throwable e) { android.util.Log.w(TAG, "second display: surface gone", e); }
        }

        @Override public boolean onTouch(View v, MotionEvent e) {
            int w = Math.max(1, v.getWidth()), h = Math.max(1, v.getHeight());
            try { nativeTouch(e.getActionMasked(), e.getX() / w, e.getY() / h); } catch (Throwable t) { android.util.Log.w(TAG, "second display: touch", t); }
            return true;
        }
    }
}
