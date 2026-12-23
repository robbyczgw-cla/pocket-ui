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
 *  The built-in player takes over the deck's display when its own window is ready.
 *  External emulators get the display at launch. The view going to the background dismisses it too (`stop`); its start lists the displays again and the view
 *  asks for the deck again. The natives are in libpocket_handheld (android/handheld/app_android_second.rs), loaded by
 *  HandheldActivity before this class is used. */
final class SecondDisplay implements DisplayManager.DisplayListener {
    private static final String TAG = "PocketHandheld";
    /** QA: `adb shell setprop debug.pocketui.second builtin-below` makes the second display count as a built-in panel below
     *  the shelf (an emulator's or an overlay display standing in for a dual-screen handheld); `builtin-above` above. */
    private static final String FORCE_PROP = "debug.pocketui.second";

    static native void nativeDisplays(String table, String make, String model, String force, int ownDisplay);
    /** `presentation`: the deck window's own number ({@link #presentations}), so a late report of an earlier window
     *  never replaces or empties the surface of the one shown now (`second_display::SurfaceSlot`). */
    static native void nativeSurface(android.view.Surface surface, int w, int h, int presentation);
    static native void nativeSurfaceGone(int presentation);
    static native void nativeTouch(int action, int pointerId, float x, float y);
    static native void nativeFocusLost(boolean resumed, boolean deck);

    /** App-internal, unexported Messenger protocol between `PlayerActivity` (`:player`) and `SecondDisplay` (`:handheld`). */
    static final int MSG_PLAYER_STARTED = 1;
    static final int MSG_PLAYER_ENDED = 2;
    /** Sent first, before `PlayerActivity` takes `:player` over: the process watch for the launch (`KEY_PROCESS_BINDER`). */
    static final int MSG_PLAYER_ATTACHED = 3;
    static final String KEY_LAUNCH_ID = "launchId";
    static final String KEY_SESSION_TOKEN = "sessionToken";
    static final String KEY_TASK_ID = "taskId";
    static final String KEY_DISPLAY_ID = "displayId";
    static final String KEY_PROCESS_BINDER = "processBinder";
    static final String KEY_REASON = "reason";

    interface SessionListener {
        void onSecondaryPlayerEnded(long launchId);
    }

    /** Prepared secondary-display launch derived from a fresh clone of the caller's intent (never mutates base intent). */
    static final class SecondaryLaunch {
        final Intent intent;
        final android.os.Bundle options;
        final DisplayGuard.LaunchTicket ticket;
        final boolean ours;

        SecondaryLaunch(Intent intent, android.os.Bundle options, DisplayGuard.LaunchTicket ticket, boolean ours) {
            this.intent = intent;
            this.options = options;
            this.ticket = ticket;
            this.ours = ours;
        }
    }

    private final android.app.Activity activity;
    private final SessionListener sessionListener;
    private final DisplayManager displays;
    private final android.os.Handler ui = new android.os.Handler(android.os.Looper.getMainLooper());
    private final java.security.SecureRandom rng = new java.security.SecureRandom();
    /** Concrete session coordinator shared with `HandheldActivity` (launchId, token, taskId, deck lock). */
    final DisplayGuard.SecondarySession session = new DisplayGuard.SecondarySession();
    private android.os.IBinder linkedBinder;
    private android.os.IBinder.DeathRecipient linkedDeath;
    /** Unexported Binder channel passed only into our non-exported `PlayerActivity` launch intents. */
    private final android.os.Messenger sessionMessenger = new android.os.Messenger(
        new android.os.Handler(android.os.Looper.getMainLooper(), msg -> {
            android.os.Bundle data = msg.getData();
            if (data == null) return true;
            long launchId = data.getLong(KEY_LAUNCH_ID, 0L);
            String token = data.getString(KEY_SESSION_TOKEN);
            if (msg.what == MSG_PLAYER_STARTED) {
                int taskId = data.getInt(KEY_TASK_ID, -1);
                int displayId = data.getInt(KEY_DISPLAY_ID, -1);
                android.os.IBinder binder = data.getBinder(KEY_PROCESS_BINDER);
                onPlayerStarted(launchId, token, taskId, displayId, binder);
            } else if (msg.what == MSG_PLAYER_ATTACHED) {
                onPlayerAttached(launchId, token, data.getBinder(KEY_PROCESS_BINDER));
            } else if (msg.what == MSG_PLAYER_ENDED) {
                String reason = data.getString(KEY_REASON, "ended");
                completeSecondarySession(launchId, token, reason);
            }
            return true;
        })
    );
    /** The deck's Presentation, while shown. */
    private Deck deck;
    /** The display the view wants the deck on (-1: none), kept while the view is in the background. */
    private int wanted = -1;
    /** The display the next game opens on (-1: where Android puts it). */
    private volatile int gameDisplay = -1;
    /** Our player's lower display for the next game (-1: none), its mode and the paused deck's file (`player`). */
    private volatile int playerDisplay = -1;
    private volatile String playerMode = "", playerPicture = "";
    /** What the next game of ours hands its lower display for While playing (`playerReading`, PlayerSecond.READING). */
    private volatile String[] playerReading = new String[PlayerSecond.READING.length];
    private volatile int[] playerColours = new int[PlayerSecond.COLOURS.length];
    private volatile String playerLabels = "";
    /** Our player is taking the display over: the deck (faded to black by now) stays until the view stops, so nothing of
     *  Android's shows there between the two. */
    private final DisplayGuard.DeckHandoff handoff = new DisplayGuard.DeckHandoff();
    private boolean started;
    private String lastTable = "";
    private int lastOwnDisplay = -1;
    /** Presentations Android took away by itself (its display's size changed) that were shown again, in a row. */
    private int reshown;
    /** Deck windows made so far: each one's number goes with its surface reports. */
    private int presentations;
    /** The view is resumed, and its window is the one that gets the pad's keys (`onTopResumedActivityChanged`). */
    private boolean resumed, top = true;

    SecondDisplay(android.app.Activity activity, SessionListener sessionListener) {
        this.activity = activity;
        this.sessionListener = sessionListener;
        this.displays = (DisplayManager) activity.getSystemService(android.content.Context.DISPLAY_SERVICE);
    }

    void destroy() {
        unlinkDeath();
    }

    private String nextToken() {
        byte[] bytes = new byte[16];
        rng.nextBytes(bytes);
        StringBuilder sb = new StringBuilder(32);
        for (byte b : bytes) {
            sb.append(Character.forDigit((b >>> 4) & 0xf, 16));
            sb.append(Character.forDigit(b & 0xf, 16));
        }
        return sb.toString();
    }

    private void onPlayerStarted(long launchId, String token, int taskId, int displayId, android.os.IBinder binder) {
        if (!session.onStarted(launchId, token, taskId, displayId)) {
            android.util.Log.i(TAG, "second display: ignored stale/foreign player start (launchId=" + launchId + ")");
            return;
        }
        android.util.Log.i(TAG, "second display: secondary player started (launchId=" + launchId + ", taskId=" + taskId + ", display=" + displayId + ")");
        watch(launchId, token, binder);
    }

    /** The launch's `PlayerActivity` reached `:player`, before it takes the process over: its death ends the session. */
    private void onPlayerAttached(long launchId, String token, android.os.IBinder binder) {
        if (!session.onAttached(launchId, token)) {
            android.util.Log.i(TAG, "second display: ignored stale/foreign player watch (launchId=" + launchId + ")");
            return;
        }
        watch(launchId, token, binder);
    }

    /** Watches `binder`'s process for the session `launchId` (once per binder: the start's report keeps the attach's). */
    private void watch(long launchId, String token, android.os.IBinder binder) {
        if (binder == null || binder == linkedBinder) return;
        unlinkDeath();
        final android.os.IBinder.DeathRecipient death = () -> ui.post(() -> completeSecondarySessionFromDeath(launchId, token, "player process ended"));
        try {
            binder.linkToDeath(death, 0);
            linkedBinder = binder;
            linkedDeath = death;
        } catch (android.os.RemoteException e) {
            completeSecondarySessionFromDeath(launchId, token, "player process already dead");
        }
    }

    private void unlinkDeath() {
        android.os.IBinder b = linkedBinder;
        android.os.IBinder.DeathRecipient d = linkedDeath;
        linkedBinder = null;
        linkedDeath = null;
        if (b != null && d != null) {
            try { b.unlinkToDeath(d, 0); } catch (RuntimeException ignored) {}
        }
    }

    /** Unified idempotent completion for confirmed native core teardown (`MSG_PLAYER_ENDED`). */
    void completeSecondarySession(long launchId, String token, String reason) {
        if (!session.onEnded(launchId, token)) return;
        finishSecondarySession(launchId, reason);
    }

    /** Unified idempotent completion for confirmed `:player` process death (`linkToDeath`). */
    void completeSecondarySessionFromDeath(long launchId, String token, String reason) {
        if (!session.onProcessDied(launchId, token)) return;
        finishSecondarySession(launchId, reason);
    }

    private void finishSecondarySession(long launchId, String reason) {
        unlinkDeath();
        android.util.Log.i(TAG, "second display: secondary player session " + launchId + " ended (" + reason + ")");
        if (sessionListener != null) {
            sessionListener.onSecondaryPlayerEnded(launchId);
        }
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
        handoff.reserve(-1);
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
        if (session.onDisplayRemoved(id)) {
            android.util.Log.i(TAG, "second display: display " + id + " removed while secondary session " + session.activeLaunchId() + " active");
        }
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
            handoff.reserve(-1);
            wanted = id;
            reshown = 0;
            open();
        });
        return "";
    }

    /** The view wants no deck (no second display, switched off, a game). While our player takes the display over, the
     *  deck stays black until the view stops (`stop`). */
    String hide() {
        ui.post(() -> {
            wanted = -1;
            if (deck != null && handoff.covers(deck.getDisplay().getDisplayId())) return;
            dismiss("the view asked");
        });
        return "";
    }

    /** The display the next game opens on (-1: where Android puts it). */
    String game(int id) {
        gameDisplay = id;
        return "";
    }

    /** The next game's reading for While playing (src/lower_reading.rs): its texts and paths in PlayerSecond.READING
     *  order, the theme's colours and the translated words. Set just before `player`, from the same native loop. */
    void playerReading(String[] values, int[] colours, String labels) {
        String[] v = new String[PlayerSecond.READING.length];
        for (int i = 0; i < v.length; i++) v[i] = values != null && i < values.length && values[i] != null ? values[i] : "";
        int[] c = new int[PlayerSecond.COLOURS.length];
        for (int i = 0; i < c.length; i++) c[i] = colours != null && i < colours.length ? colours[i] : 0xff000000;
        playerReading = v;
        playerColours = c;
        playerLabels = labels == null ? "" : labels;
    }

    /** Our player's lower display for the next game of ours (-1: none), its mode and the paused deck's file. */
    String player(int id, String mode, String picture) {
        playerPicture = picture == null ? "" : picture;
        playerMode = mode == null ? "" : mode;
        playerDisplay = id;
        // Posted in order with show/hide from the same native event loop. Waiting for
        // prepareTopLaunch here would leave Android's secondary launcher exposed.
        ui.post(() -> handoff.reserve(id));
        return "";
    }

    private void open() {
        if (!started || wanted < 0 || session.isDeckLocked()) return;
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
        Deck made = new Deck(activity, d, ++presentations);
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

    /**
     * Pre-checks and prepares a secondary-display launch from an unmodified clone of `baseIntent`.
     * Returns null when the launch should run on the shelf's default display instead (single screen, `Play on: Top`,
     * missing/off target display, or Android refusing `isActivityStartAllowedOnDisplay`).
     */
    SecondaryLaunch prepareSecondaryLaunch(Intent baseIntent) {
        int own = ownDisplayId(activity);
        boolean ours = baseIntent.getComponent() != null && PlayerActivity.class.getName().equals(baseIntent.getComponent().getClassName());
        int id = gameDisplay;
        Display targetDisplay = (id >= 0 && displays != null) ? displays.getDisplay(id) : null;
        boolean targetAvailable = DisplayGuard.isDisplayUsable(
            targetDisplay != null,
            targetDisplay != null ? targetDisplay.getState() : DisplayGuard.DISPLAY_STATE_OFF
        );
        boolean hasNewTask = (baseIntent.getFlags() & Intent.FLAG_ACTIVITY_NEW_TASK) != 0;
        boolean startAllowed = true;
        if (targetAvailable && (ours || hasNewTask) && android.os.Build.VERSION.SDK_INT >= 29) {
            Intent probe = ours
                ? new Intent(baseIntent).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_MULTIPLE_TASK)
                : new Intent(baseIntent);
            android.app.ActivityManager am = activity.getSystemService(android.app.ActivityManager.class);
            if (am == null || !am.isActivityStartAllowedOnDisplay(activity, id, probe)) {
                android.util.Log.i(TAG, "second display: Android doesn't allow the game on display " + id);
                startAllowed = false;
            }
        }
        if (!DisplayGuard.canLaunchGameOnDisplay(android.os.Build.VERSION.SDK_INT, own, id, targetAvailable, startAllowed, ours || hasNewTask)) {
            return null;
        }
        handoff.reserve(-1);
        dismiss("a game starts on display " + id);
        Intent launchIntent = new Intent(baseIntent);
        DisplayGuard.LaunchTicket ticket = null;
        if (ours) {
            ticket = session.begin(id, nextToken());
            launchIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_MULTIPLE_TASK);
            launchIntent.putExtra(PlayerActivity.EXTRA_SECONDARY_DISPLAY, id);
            launchIntent.putExtra(PlayerActivity.EXTRA_RETURN_DISPLAY, own >= 0 ? own : Display.DEFAULT_DISPLAY);
            launchIntent.putExtra(PlayerActivity.EXTRA_LAUNCH_ID, ticket.launchId);
            launchIntent.putExtra(PlayerActivity.EXTRA_SESSION_TOKEN, ticket.token);
            launchIntent.putExtra(PlayerActivity.EXTRA_SESSION_MESSENGER, sessionMessenger);
        }
        android.util.Log.i(TAG, "second display: the game opens on display " + id);
        android.os.Bundle options = android.app.ActivityOptions.makeBasic().setLaunchDisplayId(id).toBundle();
        return new SecondaryLaunch(launchIntent, options, ticket, ours);
    }

    /** Aborts a prepared secondary launch that failed inside `startActivity(intent, options)` before fallback to top. */
    void launchAborted(DisplayGuard.LaunchTicket ticket) {
        if (ticket != null) {
            session.onLaunchAborted(ticket.launchId);
        }
    }

    /**
     * Prepares a complete normal top-display launch on a clean `topIntent` (used both for normal top launches and for
     * pre-check / runtime fallbacks): attaches `PlayerSecond` extras and keeps the deck black when a lower panel is present.
     */
    void prepareTopLaunch(Intent topIntent) {
        int own = ownDisplayId(activity);
        boolean ours = topIntent.getComponent() != null && PlayerActivity.class.getName().equals(topIntent.getComponent().getClassName());
        int lower = playerDisplay;
        if (ours && DisplayGuard.canPresentOn(own, lower) && displays != null && displays.getDisplay(lower) != null) {
            topIntent.putExtra(PlayerSecond.DISPLAY, lower).putExtra(PlayerSecond.MODE, playerMode).putExtra(PlayerSecond.PICTURE, playerPicture);
            String[] reading = LowerManualPager.clampReadingExtras(playerReading);
            for (int i = 0; i < PlayerSecond.READING.length; i++) topIntent.putExtra(PlayerSecond.READING[i], reading[i]);
            int[] colours = playerColours;
            for (int i = 0; i < PlayerSecond.COLOURS.length; i++) topIntent.putExtra(PlayerSecond.COLOURS[i], colours[i]);
            topIntent.putExtra(PlayerSecond.LABELS, playerLabels);
            long ticket = handoff.reserve(lower);
            ui.postDelayed(() -> {
                if (handoff.expire(ticket) && wanted < 0) dismiss("the player didn't take the display over");
            }, 5000);
        } else {
            handoff.reserve(-1);
            dismiss("a game starts");
        }
    }

    /** Cleans up deck and session state when even the top-screen fallback `startActivity` throws. */
    void launchFailedCleanup() {
        handoff.reserve(-1);
        unlinkDeath();
        long active = session.activeLaunchId();
        if (active != 0) session.onLaunchAborted(active);
        if (wanted < 0) dismiss("game launch failed");
    }

    /** The deck's window: one SurfaceView, black behind it, never focusable, no system bars. */
    private static final class Deck extends android.app.Presentation implements SurfaceHolder.Callback, View.OnTouchListener {
        /** This window's number among the deck windows (`nativeSurface`). */
        private final int presentation;
        /** Tracks the active primary pointer so multi-touch never lets a second finger hijack drags or tap keys. */
        private final DisplayGuard.PrimaryTouch primaryTouch = new DisplayGuard.PrimaryTouch();

        Deck(android.content.Context outer, Display display, int presentation) {
            super(outer, display);
            this.presentation = presentation;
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
            try { nativeSurface(holder.getSurface(), w, h, presentation); } catch (Throwable e) { android.util.Log.w(TAG, "second display: surface", e); }
        }
        @Override public void surfaceDestroyed(SurfaceHolder holder) {
            primaryTouch.reset();
            // Returns once a frame being painted into it has ended: nothing paints into it afterwards.
            try { nativeSurfaceGone(presentation); } catch (Throwable e) { android.util.Log.w(TAG, "second display: surface gone", e); }
        }

        @Override public boolean onTouch(View v, MotionEvent e) {
            int w = Math.max(1, v.getWidth()), h = Math.max(1, v.getHeight());
            int action = e.getActionMasked();
            DisplayGuard.PrimaryTouch.Event out = null;
            if (action == MotionEvent.ACTION_DOWN) {
                int idx = e.getActionIndex();
                out = primaryTouch.onDown(e.getPointerId(idx), e.getX(idx) / w, e.getY(idx) / h);
            } else if (action == MotionEvent.ACTION_POINTER_DOWN) {
                int idx = e.getActionIndex();
                out = primaryTouch.onPointerDown(e.getPointerId(idx), e.getX(idx) / w, e.getY(idx) / h);
            } else if (action == MotionEvent.ACTION_MOVE) {
                int id = primaryTouch.activePointerId();
                int idx = id >= 0 ? e.findPointerIndex(id) : -1;
                if (idx >= 0) out = primaryTouch.onMove(id, e.getX(idx) / w, e.getY(idx) / h);
            } else if (action == MotionEvent.ACTION_POINTER_UP) {
                int idx = e.getActionIndex();
                out = primaryTouch.onPointerUp(e.getPointerId(idx), e.getX(idx) / w, e.getY(idx) / h);
            } else if (action == MotionEvent.ACTION_UP) {
                int idx = e.getActionIndex();
                out = primaryTouch.onUp(e.getPointerId(idx), e.getX(idx) / w, e.getY(idx) / h);
            } else if (action == MotionEvent.ACTION_CANCEL) {
                out = primaryTouch.onCancel();
            }
            if (out != null) {
                try { nativeTouch(out.action, out.pointerId, out.x, out.y); } catch (Throwable t) { android.util.Log.w(TAG, "second display: touch", t); }
            }
            return true;
        }
    }
}
