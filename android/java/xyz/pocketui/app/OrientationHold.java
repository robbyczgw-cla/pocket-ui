package xyz.pocketui.app;

/**
 * Landscape for an emulator app a game was started in from the handheld view (Android idea 4, 02.12.2026). Several of them
 * ask Android for nothing (NetherSX2's EmulationActivity, Azahar's "user" turn, ARMSX2's "Use Device Setting"), so on a
 * handheld whose panel is upright by nature (the RG556) the game came up a quarter turn against the pad. Another app's
 * settings are closed to us without root; Android itself lets any visible window that is not an app's ask for a turn
 * (WindowManager's DisplayArea.Tokens: the first visible non-app window with a screenOrientation of its own decides), and the
 * rotation-lock apps rely on it. So while such a game is in front, the pause menu's service (PadWatch) keeps an empty,
 * untouchable window of one pixel that asks for the same turn the shelf asks for (`Orientation.wanted`): the long way round
 * with a controller, nothing of its own on a square panel. It goes the moment anything else is in front.
 * Without Android extras' pause menu switched on there is no such window; the app's setup card names its own setting.
 * Only the PS1 and PS2 apps (`holds`): Azahar has a real portrait choice for the 3DS's stacked screens, and our window
 * would win over it (Sol's review); Dolphin asks for landscape itself. Never over Android's lock screen: the window goes
 * when the screen goes off or the keyguard is up, and comes back on unlock (Sol's review).
 * `wanted` and `holds` are the pure rules (scripts/android/test/OrientationHoldTest.java); the rest adds and removes the window.
 */
final class OrientationHold {
    /** What to hold: `armed` a game we started is in front (PadWatch.armed), `controller` a pad is there, `square` the panel. */
    static int wanted(boolean armed, boolean controller, boolean square) {
        if (!armed) return Orientation.UNSPECIFIED;
        return Orientation.wanted(controller, false, false, square) == Orientation.SENSOR_LANDSCAPE ? Orientation.SENSOR_LANDSCAPE : Orientation.UNSPECIFIED;
    }

    /** The apps the hold is for: NetherSX2 (and its builds), ARMSX2 (all three) and DuckStation. */
    static boolean holds(String pkg) {
        switch (pkg) {
            case "xyz.aethersx2.android": case "xyz.nethersx2.android": case "xyz.aethersx2.tturnip": case "xyz.aethersx2.cturnip":
            case "com.armsx2": case "come.nanodata.armsx2": case "com.armsx2.nightly":
            case "com.github.stenzek.duckstation":
                return true;
            default:
                return false;
        }
    }

    private final android.content.Context context;
    private android.view.View view;
    private int held = Orientation.UNSPECIFIED;
    /** The last `update`'s answer, for the unlock (USER_PRESENT) to bring the hold back without a window change. */
    private boolean lastArmed;
    private android.content.BroadcastReceiver screen;

    OrientationHold(android.content.Context context) {
        this.context = context;
    }

    /** Called on every window change and when the menu service ends (`armed` false). Main thread. */
    void update(boolean armed) {
        lastArmed = armed;
        if (armed) listen();
        android.app.KeyguardManager keyguard = (android.app.KeyguardManager) context.getSystemService(android.content.Context.KEYGUARD_SERVICE);
        boolean locked = keyguard != null && keyguard.isKeyguardLocked();
        int want = armed && !locked ? wanted(true, controller(), square()) : Orientation.UNSPECIFIED;
        if (want == held) return;
        release();
        if (want == Orientation.UNSPECIFIED) return;
        try {
            android.view.WindowManager.LayoutParams lp = new android.view.WindowManager.LayoutParams(1, 1,
                android.view.WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
                android.view.WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE | android.view.WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE
                    | android.view.WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
                android.graphics.PixelFormat.TRANSLUCENT);
            lp.gravity = android.view.Gravity.TOP | android.view.Gravity.START;
            lp.screenOrientation = want;
            android.view.View v = new android.view.View(context);
            ((android.view.WindowManager) context.getSystemService(android.content.Context.WINDOW_SERVICE)).addView(v, lp);
            view = v;
            held = want;
            android.util.Log.i("PadWatch", "landscape held for the game in front");
        } catch (RuntimeException e) {
            android.util.Log.w("PadWatch", "landscape hold: no window", e);
        }
    }

    /** Screen off: the window goes before the lock screen shows; unlocked: `update` again with the last answer. */
    private void listen() {
        if (screen != null) return;
        screen = new android.content.BroadcastReceiver() {
            @Override public void onReceive(android.content.Context c, android.content.Intent i) {
                if (android.content.Intent.ACTION_SCREEN_OFF.equals(i.getAction())) release();
                else update(lastArmed);
            }
        };
        android.content.IntentFilter filter = new android.content.IntentFilter(android.content.Intent.ACTION_SCREEN_OFF);
        filter.addAction(android.content.Intent.ACTION_USER_PRESENT);
        try {
            context.registerReceiver(screen, filter);
        } catch (RuntimeException e) {
            screen = null;
        }
    }

    /** The service ends: the window and the receiver go. */
    void close() {
        lastArmed = false;
        release();
        if (screen == null) return;
        try {
            context.unregisterReceiver(screen);
        } catch (RuntimeException ignored) { }
        screen = null;
    }

    /** The window goes (nothing held). */
    void release() {
        android.view.View v = view;
        view = null;
        held = Orientation.UNSPECIFIED;
        if (v == null) return;
        try {
            ((android.view.WindowManager) context.getSystemService(android.content.Context.WINDOW_SERVICE)).removeView(v);
        } catch (RuntimeException ignored) { }
    }

    /** A pad or joystick that is not virtual, as the player counts it (a handheld's built-in pad is one). */
    private static boolean controller() {
        for (int id : android.view.InputDevice.getDeviceIds()) {
            android.view.InputDevice d = android.view.InputDevice.getDevice(id);
            if (d == null || d.isVirtual()) continue;
            int s = d.getSources();
            if ((s & android.view.InputDevice.SOURCE_GAMEPAD) == android.view.InputDevice.SOURCE_GAMEPAD
                || (s & android.view.InputDevice.SOURCE_JOYSTICK) == android.view.InputDevice.SOURCE_JOYSTICK) return true;
        }
        return false;
    }

    /** The panel's own size is square (`Orientation.square`), read from the display, not a window. */
    @SuppressWarnings("deprecation")
    private boolean square() {
        android.graphics.Point size = new android.graphics.Point();
        ((android.view.WindowManager) context.getSystemService(android.content.Context.WINDOW_SERVICE)).getDefaultDisplay().getRealSize(size);
        return Orientation.square(size.x, size.y);
    }
}
