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
    /** How long the old view's process may take to end; then the view opens anyway. Known limit (review 03.12.2026): an end
     *  that hangs longer can swallow this start, and the player is on Android's home screen, as without the start; the
     *  RG556 ended its view in about 0.2 s. */
    static final long WAIT_MS = 10000;
    private static final long STEP_MS = 100;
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
        if (viewRunning() && waited < WAIT_MS) {
            handler.postDelayed(this::step, STEP_MS);
            return;
        }
        android.util.Log.i(TAG, "restart: the view opens again after " + waited + " ms");
        try {
            startActivity(Views.open(this, Views.HANDHELD));
        } catch (RuntimeException e) {
            android.util.Log.w(TAG, "restart: view not opened", e);
        }
        finish();
        overridePendingTransition(0, 0);
    }

    /** The handheld view's process (`android:process=":handheld"`) still runs. */
    private boolean viewRunning() {
        android.app.ActivityManager am = (android.app.ActivityManager) getSystemService(ACTIVITY_SERVICE);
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
