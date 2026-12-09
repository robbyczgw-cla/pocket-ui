package xyz.pocketui.app;

import android.content.Context;
import android.content.Intent;
import java.io.File;

/** The app's one view: "handheld" (the Linux pages, HandheldActivity, for the built-in pad, a controller or touch). Until
 *  0.9 there was a second one, "mobile" (the touch pages, PocketActivity), chosen in Settings → View; that view is gone
 *  and a stored "mobile" now reads as handheld. One small file in the app's folder (`chosen`, `save`), kept so an old
 *  answer still reads (scripts/android/test/ViewsTest.java). The old launcher entry (".PocketActivity") is an alias of
 *  HandheldActivity in the manifest, so a home-screen icon, a chosen Home app and a TV's row still open it. */
final class Views {
    static final String HANDHELD = "handheld", MOBILE = "mobile";
    private Views() {}

    private static File file(Context context) { return new File(context.getFilesDir(), "view"); }

    /** The view: always Handheld. A first start (or a file that doesn't read) keeps that answer; an old "mobile" reads as
     *  Handheld (the file is left as it is). */
    static String chosen(Context context) {
        File f = file(context);
        try (java.io.FileInputStream in = new java.io.FileInputStream(f)) {
            byte[] b = new byte[16];
            int n = in.read(b);
            String v = n > 0 ? new String(b, 0, n, "UTF-8").trim() : "";
            if (v.equals(HANDHELD) || v.equals(MOBILE)) return HANDHELD;
        } catch (java.io.IOException ignored) {}
        save(context, HANDHELD);
        android.util.Log.i("PocketMvp", "view: first start chose " + HANDHELD);
        return HANDHELD;
    }

    static void save(Context context, String view) {
        File f = file(context), tmp = new File(f.getPath() + ".part");
        try (java.io.FileOutputStream out = new java.io.FileOutputStream(tmp)) {
            out.write(view.getBytes("UTF-8"));
            out.getFD().sync();
        } catch (java.io.IOException e) { android.util.Log.w("PocketMvp", "view: not saved", e); return; }
        if (!tmp.renameTo(f)) android.util.Log.w("PocketMvp", "view: not saved");
    }

    /** The view in front: its task as it was when it is there (a paused game on top stays: starting a singleTask Activity
     *  would clear it away), else its Activity in a task of its own. `view` is ignored: there is
     *  one view. */
    static void show(android.app.Activity from, String view) {
        String target = HandheldActivity.class.getName();
        android.app.ActivityManager am = (android.app.ActivityManager) from.getSystemService(Context.ACTIVITY_SERVICE);
        try {
            for (android.app.ActivityManager.AppTask task : am.getAppTasks()) {
                android.content.ComponentName base = task.getTaskInfo().baseActivity;
                if (base != null && base.getClassName().equals(target)) { task.moveToFront(); return; }
            }
        } catch (RuntimeException e) { android.util.Log.w("PocketMvp", "view: task not found", e); }
        from.startActivity(open(from, view));
    }

    /** A NativeActivity of ours can't end in its process (its native loop never ends; NativeActivity.onDestroy waits for
     *  it): the process ends instead, as the app ends on Linux. */
    static void endProcess(android.app.Activity activity) {
        android.util.Log.i("PocketMvp", "view: " + activity.getClass().getSimpleName() + " ends, and its process");
        android.os.Process.killProcess(android.os.Process.myPid());
    }

    /** The view's Activity (HandheldActivity), brought up in a task of its own; the caller finishes itself. `view` is
     *  ignored: there is one view. */
    static Intent open(Context context, String view) {
        return new Intent(context, HandheldActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_NO_ANIMATION);
    }
}
