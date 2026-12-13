package xyz.pocketui.app;

import android.app.Activity;
import android.content.Intent;
import android.os.Bundle;
import java.io.File;

/**
 * Where a tap on the home screen's Continue lands first (ContinueWidget, the shortcuts, ContinueTile): no window, it decides
 * and ends (docs/ANDROID-CONTINUE-WIDGET.md "A tap").
 *
 * - A game not on the list the view wrote (a stale shortcut, another app's intent): pocket-ui opens as its icon opens it, and
 *   whatever runs there stays (going to HandheldActivity, singleTask, first closed the running player above it).
 * - The game that runs now in our player (its note `android-playing.json`, the player on top of the view's task): that task
 *   comes to the front, the game goes on where it is.
 * - Another listed game: HandheldActivity with it (`HandheldActivity.noteContinue`), which starts it as the shelf's Continue.
 */
public class ContinueStart extends Activity {
    @Override protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        Intent in = getIntent();
        String path = saved != null || in == null ? null : ContinueFeed.asked(in.getAction(), in.getFlags(), in.getStringExtra(ContinueFeed.EXTRA_PATH));
        ContinueFeed feed = ContinueFeed.read(ContinueFeed.dir(getFilesDir()));
        try {
            // Its file gone too (a card out): the view would only say so after closing a running player above it.
            if (path == null || !feed.lists(path) || !new File(path).exists()) {
                android.util.Log.i("PocketContinue", "start: not on the list, pocket-ui opens");
                startActivity(ContinueWidget.openIntent(this));
            } else if (path.equals(ContinueFeed.playing(new File(getFilesDir(), "handheld")))) {
                android.util.Log.i("PocketContinue", "start: the game that runs, back to it");
                if (!toFront()) startActivity(ContinueWidget.handheldIntent(this, path));
            } else {
                startActivity(ContinueWidget.handheldIntent(this, path));
            }
        } catch (RuntimeException e) {
            android.util.Log.w("PocketContinue", "start: not opened", e);
        }
        finish();
        overridePendingTransition(0, 0);
    }

    /** The handheld view's task to the front as it is, when our player is on top of it: true then. A game in another
     *  emulator app is not (its app is a task of its own): the view takes it up again there (`RunningGame`). */
    private boolean toFront() {
        android.app.ActivityManager am = (android.app.ActivityManager) getSystemService(ACTIVITY_SERVICE);
        try {
            for (android.app.ActivityManager.AppTask task : am.getAppTasks()) {
                android.app.ActivityManager.RecentTaskInfo info = task.getTaskInfo();
                android.content.ComponentName base = info.baseActivity, top = info.topActivity;
                boolean onShelfTask = base != null && base.getClassName().equals(HandheldActivity.class.getName())
                        && top != null && top.getClassName().equals(PlayerActivity.class.getName());
                boolean onSecondaryTask = top != null && top.getClassName().equals(PlayerActivity.class.getName());
                if (onShelfTask || onSecondaryTask) { task.moveToFront(); return true; }
            }
        } catch (RuntimeException e) { android.util.Log.w("PocketContinue", "start: task not found", e); }
        return false;
    }
}
