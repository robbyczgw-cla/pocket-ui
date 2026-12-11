package xyz.pocketui.app;

import android.app.Activity;
import android.os.Bundle;

/**
 * SELECT + START held in the handheld view, "Restart pocket-ui" (`rescue::DialogKind::AndroidLeave`): the view ends as it
 * always ends (`HandheldActivity.restartView`: written, then its process `:handheld` ends) and this, in the app's main
 * process, opens it again once that process is gone. Started at once from the ending view, it could still be there and only
 * come to the front. No window of its own; not exported.
 */
public class RestartView extends Activity {
    private static final String TAG = "PocketHandheld";
    /** Optional target display id (e.g. Display.DEFAULT_DISPLAY when moving off a secondary display); -1 for Android's choice. */
    static final String EXTRA_DISPLAY = "xyz.pocketui.app.RESTART_DISPLAY";
    /** Forwarded as HandheldActivity.EXTRA_MOVED_TO_TOP so a display move never loops. */
    static final String EXTRA_MOVED_TO_TOP = "xyz.pocketui.app.RESTART_MOVED_TO_TOP";
    /** How long the old view's process may take to end before RestartView aborts rather than starting a second instance.
     *  The old process normally ends in about 0.2 s; aborting avoids spinning up a duplicate NativeActivity if it hangs. */
    static final long WAIT_MS = 10000;
    private static final long STEP_MS = 50;
    private final android.os.Handler handler = new android.os.Handler(android.os.Looper.getMainLooper());
    private long started;

    @Override protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        started = android.os.SystemClock.uptimeMillis();
        handler.post(this::step);
    }

    /** Home or Back while it waits (noHistory finishes it then): the view doesn't come up over what the player chose. */
    @Override protected void onDestroy() {
        handler.removeCallbacksAndMessages(null);
        super.onDestroy();
    }

    private void step() {
        if (isFinishing()) return;
        long waited = android.os.SystemClock.uptimeMillis() - started;
        DisplayGuard.RestartAction action = DisplayGuard.decideRestartAction(viewRunning(), waited, WAIT_MS);
        if (action == DisplayGuard.RestartAction.WAIT) {
            handler.postDelayed(this::step, STEP_MS);
            return;
        }
        if (action == DisplayGuard.RestartAction.ABORT) {
            // Re-check once before aborting in case :handheld exited right at the timeout boundary.
            if (viewRunning()) {
                android.util.Log.w(TAG, "restart: old :handheld process still running after " + waited + " ms; aborting relaunch");
                finish();
                overridePendingTransition(0, 0);
                return;
            }
        }
        android.content.Intent src = getIntent();
        String continuePath = src == null ? null : src.getStringExtra(ContinueFeed.EXTRA_PATH);
        boolean asHome = DisplayGuard.shouldRelaunchAsHome(holdsHomeRole(), continuePath);
        android.content.Intent target = asHome
            ? new android.content.Intent(android.content.Intent.ACTION_MAIN)
                .addCategory(android.content.Intent.CATEGORY_HOME)
                .setPackage(getPackageName())
                .addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK | android.content.Intent.FLAG_ACTIVITY_NO_ANIMATION)
            : Views.open(this, Views.HANDHELD);
        int displayId = src == null ? -1 : src.getIntExtra(EXTRA_DISPLAY, -1);
        if (src != null && src.getBooleanExtra(EXTRA_MOVED_TO_TOP, false)) {
            target.addFlags(android.content.Intent.FLAG_ACTIVITY_CLEAR_TOP).putExtra(HandheldActivity.EXTRA_MOVED_TO_TOP, true);
        }
        if (continuePath != null && !continuePath.isEmpty()) {
            target.setAction(ContinueFeed.ACTION).putExtra(ContinueFeed.EXTRA_PATH, continuePath);
        }
        android.os.Bundle options = null;
        if (displayId >= 0) {
            android.hardware.display.DisplayManager dm = (android.hardware.display.DisplayManager) getSystemService(DISPLAY_SERVICE);
            if (dm != null && dm.getDisplay(displayId) != null) {
                boolean allowed = true;
                if (android.os.Build.VERSION.SDK_INT >= 29) {
                    android.app.ActivityManager am = getSystemService(android.app.ActivityManager.class);
                    allowed = am != null && am.isActivityStartAllowedOnDisplay(this, displayId, target);
                }
                if (allowed) {
                    options = android.app.ActivityOptions.makeBasic().setLaunchDisplayId(displayId).toBundle();
                }
            }
        }
        android.util.Log.i(TAG, "restart: the view opens again after " + waited + " ms" + (asHome ? " as home" : "") + (displayId >= 0 ? " on display " + displayId : ""));
        try {
            if (options != null) startActivity(target, options); else startActivity(target);
        } catch (RuntimeException e) {
            android.util.Log.w(TAG, "restart: view not opened", e);
            if (asHome) {
                try {
                    android.content.Intent fallback = Views.open(this, Views.HANDHELD);
                    if (options != null) startActivity(fallback, options); else startActivity(fallback);
                } catch (RuntimeException fallbackErr) {
                    android.util.Log.w(TAG, "restart: fallback view not opened", fallbackErr);
                }
            }
        }
        finish();
        overridePendingTransition(0, 0);
    }

    /** Whether pocket-ui currently holds Android's Home role. */
    private boolean holdsHomeRole() {
        try {
            if (android.os.Build.VERSION.SDK_INT >= 29) {
                android.app.role.RoleManager roles = getSystemService(android.app.role.RoleManager.class);
                return roles != null && roles.isRoleHeld(android.app.role.RoleManager.ROLE_HOME);
            }
            android.content.Intent home = new android.content.Intent(android.content.Intent.ACTION_MAIN)
                .addCategory(android.content.Intent.CATEGORY_HOME);
            android.content.pm.ResolveInfo found = getPackageManager().resolveActivity(home, android.content.pm.PackageManager.MATCH_DEFAULT_ONLY);
            return found != null && found.activityInfo != null && getPackageName().equals(found.activityInfo.packageName);
        } catch (RuntimeException e) {
            android.util.Log.w(TAG, "restart: home role not read", e);
            return false;
        }
    }

    /** The handheld view's process (`android:process=":handheld"`) still runs. */
    private boolean viewRunning() {
        android.app.ActivityManager am = (android.app.ActivityManager) getSystemService(ACTIVITY_SERVICE);
        if (am == null) return false;
        String name = getPackageName() + ":handheld";
        try {
            java.util.List<android.app.ActivityManager.RunningAppProcessInfo> all = am.getRunningAppProcesses();
            if (all == null) return false;
            for (android.app.ActivityManager.RunningAppProcessInfo p : all) {
                if (name.equals(p.processName)) return true;
            }
        } catch (RuntimeException e) {
            android.util.Log.w(TAG, "restart: processes not read", e);
        }
        return false;
    }
}
