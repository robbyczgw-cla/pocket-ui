package xyz.pocketui.app;

import android.content.Intent;
import android.net.Uri;

/** The handheld view (android/handheld): the Linux app's pages in libpocket_handheld, over the same Android I/O as the Mobile
 *  view (PocketBase), in a process of its own (the app ends its process when it ends, as on Linux). It reads the games where
 *  they are, so it asks for All files access once, explained, with Android's folder picker as the other way (src/android_handheld/picked.rs). */
public class HandheldActivity extends PocketBase {
    static { System.loadLibrary("pocket_handheld"); }
    @Override protected boolean ownsBrightness() { return true; }
    /** No Android dialog over the view: a start that failed is said on the shelf (`launch_attempt.rs`). */
    @Override protected boolean dialogs() { return false; }
    /** The Linux pages fill their window edge to edge (no safe insets): on a phone with a camera hole the window keeps out
     *  of the hole's edge, so nothing of a page is under it (19.11.2026, 20:9 phones: the hole stood over the pause menu
     *  and the game info). A handheld without one (Retroid Pocket Mini V2) keeps its whole panel. */
    @Override protected int cutoutMode() { return android.view.WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_NEVER; }
    @Override protected native boolean nativeBack();
    @Override protected native void nativeConfigurationChanged();
    @Override protected native String nativePrepareDocument(int fd,String key,String name);
    @Override protected native void nativePadGone();
    @Override protected native boolean nativeLaunchWanted(long attempt,boolean taking);
    @Override protected native void nativeLaunchTaken(long attempt,boolean handed,String why);

    private native void nativeEnding();
    /** "Choose cover…" on a game's card (src/app_cover_pick.rs): picked, cancelled, too-big, no-picker or failed. */
    private native void nativeCoverPicked(String outcome);
    /** `PlayerActivity` launched on a secondary display (`Play on: Lower screen`) finished core teardown and acknowledged `launchId`. */
    private native void nativePlayerEnded(long launchId);
    /** Actual display/task launch outcome reported to Rust (`app_android.rs`), keeping fallback and error paths in sync. */
    private native void nativeLaunchRoute(long attempt, boolean secondary, long launchId, long handOff, boolean failed, String error);
    /** Android put this view in front again (`onResume`, `onNewIntent`): the native loop looks whether a game still out
     *  never took the view over (Home pressed while the player was opening), `app_android.rs` `android_view_in_front`.
     *  `handOffs`: the starts handed to Android so far, so a call made before this start's hand-over never ends it. */
    private native void nativeViewInFront(long handOffs);
    /** The view is in front (`onResume`) or not (`onPause`: Home, another app, the screen off): the web companion
     *  listens only while it is in front (src/app_web.rs `web_in_front`). */
    private native void nativeWebInFront(boolean front);
    /** Every start handed to Android (`startGame`), counted for the process (the native loop outlives a new Activity):
     *  the route and the view in front carry it, so the loop tells a view in front after this start from one before it. */
    private static final java.util.concurrent.atomic.AtomicLong HAND_OFFS = new java.util.concurrent.atomic.AtomicLong();

    private static final int PICK_COVER = 52;
    /** One-shot guard set when this Activity moved itself from a secondary display to the default display, preventing any loop if Android places it back. */
    static final String EXTRA_MOVED_TO_TOP = "xyz.pocketui.app.MOVED_TO_TOP";
    /** Process-wide latch: NativeActivity/winit::EventLoop may start at most once in `:handheld`. */
    private static final java.util.concurrent.atomic.AtomicBoolean NATIVE_STARTED = new java.util.concurrent.atomic.AtomicBoolean(false);
    /** True only on the single HandheldActivity instance that claimed NATIVE_STARTED. */
    private boolean ownsNative;
    /** The game the home screen's Continue asked for (ContinueWidget, the shortcuts, ContinueTile), until the view takes it. */
    private static volatile String continueAsked;
    @Override protected void onCreate(android.os.Bundle saved) {
        Intent in = getIntent();
        // Made again by Android with its old state (after its process ended): the start's intent is not asked again.
        String pendingContinue = (saved == null && in != null)
            ? ContinueFeed.asked(in.getAction(), in.getFlags(), in.getStringExtra(ContinueFeed.EXTRA_PATH))
            : null;
        boolean homeLaunch = in != null && DisplayGuard.isHomeLaunch(in.getAction(), in.hasCategory(Intent.CATEGORY_HOME));
        // Another HandheldActivity already started NativeActivity (winit::EventLoop) in this `:handheld` process
        // (for example, Android opening a separate CATEGORY_HOME task after switching to ROLE_HOME).
        // Never call super.onCreate(saved): NativeActivity would spawn a second android_main thread and abort in winit.
        if (DisplayGuard.isDuplicateProcessInstance(NATIVE_STARTED.get())) {
            restartFreshProcess(pendingContinue, homeLaunch, false, true);
            return;
        }
        // Moving off a secondary display before super.onCreate avoids spinning up NativeActivity/android_main on it.
        if (shouldMoveToMainDisplay(in) && launchOnMainDisplay(pendingContinue, homeLaunch, true)) {
            finish();
            overridePendingTransition(0, 0);
            Views.endProcess(this);
            return;
        }
        if (!DisplayGuard.tryClaimNativeStart(NATIVE_STARTED)) {
            restartFreshProcess(pendingContinue, homeLaunch, false, true);
            return;
        }
        ownsNative = true;
        super.onCreate(saved);
        if (pendingContinue != null) {
            continueAsked = pendingContinue;
            android.util.Log.i("PocketHandheld", "continue: asked from the home screen");
        }
    }
    /** Flushes the running native instance within a bounded background budget, hands off to RestartView on Display.DEFAULT_DISPLAY, and ends `:handheld` only if the handoff started. */
    private void restartFreshProcess(String continuePath, boolean homeLaunch, boolean markMovedToTop, boolean flushNative) {
        android.util.Log.i("PocketHandheld", "duplicate instance in :handheld (home=" + homeLaunch + "), restarting cleanly on default display");
        if (flushNative) {
            flushNativeBounded();
        }
        boolean started = launchOnMainDisplay(continuePath, homeLaunch, markMovedToTop);
        finish();
        overridePendingTransition(0, 0);
        if (DisplayGuard.shouldEndProcessAfterHandoff(started)) {
            Views.endProcess(this);
        } else {
            android.util.Log.w("PocketHandheld", "duplicate instance: RestartView could not start; keeping :handheld alive");
        }
    }
    /** Runs nativeEnding() on a short daemon thread with a tight budget so the UI thread never blocks indefinitely. */
    private void flushNativeBounded() {
        boolean finished = DisplayGuard.runBounded(() -> {
            try { nativeEnding(); } catch (Throwable t) { android.util.Log.w("PocketHandheld", "ending", t); }
        }, DisplayGuard.NATIVE_FLUSH_BUDGET_MS, "pocket-native-flush");
        if (!finished) {
            android.util.Log.w("PocketHandheld", "ending: native flush exceeded " + DisplayGuard.NATIVE_FLUSH_BUDGET_MS + " ms budget, continuing");
        }
    }
    private boolean shouldMoveToMainDisplay(Intent intent) {
        int own = SecondDisplay.ownDisplayId(this);
        boolean alreadyMoved = intent != null && intent.getBooleanExtra(EXTRA_MOVED_TO_TOP, false);
        android.hardware.display.DisplayManager dm = (android.hardware.display.DisplayManager) getSystemService(DISPLAY_SERVICE);
        android.view.Display main = dm == null ? null : dm.getDisplay(android.view.Display.DEFAULT_DISPLAY);
        boolean defaultAvailable = main != null && main.getState() != android.view.Display.STATE_OFF;
        boolean startAllowed = true;
        if (android.os.Build.VERSION.SDK_INT >= 30 && defaultAvailable && own != android.view.Display.DEFAULT_DISPLAY && !alreadyMoved) {
            android.app.ActivityManager am = getSystemService(android.app.ActivityManager.class);
            Intent target = new Intent(this, HandheldActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_NO_ANIMATION)
                .putExtra(EXTRA_MOVED_TO_TOP, true);
            if (am != null && !am.isActivityStartAllowedOnDisplay(this, android.view.Display.DEFAULT_DISPLAY, target)) {
                android.util.Log.i("PocketHandheld", "display move: Android does not allow start on default display");
                startAllowed = false;
            }
        }
        return DisplayGuard.shouldMoveToDefault(android.os.Build.VERSION.SDK_INT, own, alreadyMoved, defaultAvailable, startAllowed);
    }
    /** Hands off to RestartView in the main process so :handheld exits cleanly and reopens directly on Display.DEFAULT_DISPLAY. */
    private boolean launchOnMainDisplay(String continuePath, boolean homeLaunch, boolean markMovedToTop) {
        int own = SecondDisplay.ownDisplayId(this);
        Intent restart = new Intent(this, RestartView.class)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_NO_ANIMATION)
            .putExtra(RestartView.EXTRA_DISPLAY, android.view.Display.DEFAULT_DISPLAY);
        if (markMovedToTop) restart.putExtra(RestartView.EXTRA_MOVED_TO_TOP, true);
        if (continuePath != null) restart.putExtra(ContinueFeed.EXTRA_PATH, continuePath);
        android.os.Bundle options = null;
        if (android.os.Build.VERSION.SDK_INT >= 29) {
            android.app.ActivityManager am = getSystemService(android.app.ActivityManager.class);
            if (am != null && am.isActivityStartAllowedOnDisplay(this, android.view.Display.DEFAULT_DISPLAY, restart)) {
                options = android.app.ActivityOptions.makeBasic().setLaunchDisplayId(android.view.Display.DEFAULT_DISPLAY).toBundle();
            }
        }
        if (options != null) {
            try {
                startActivity(restart, options);
                android.util.Log.i("PocketHandheld", "display move: handoff from display " + own + " to default display " + android.view.Display.DEFAULT_DISPLAY + (homeLaunch ? " (home)" : ""));
                return true;
            } catch (RuntimeException e) {
                android.util.Log.w("PocketHandheld", "display move: launch with display options failed, retrying without options", e);
            }
        }
        try {
            startActivity(restart);
            android.util.Log.i("PocketHandheld", "display move: handoff from display " + own + " to default display " + android.view.Display.DEFAULT_DISPLAY + (homeLaunch ? " (home)" : ""));
            return true;
        } catch (RuntimeException e) {
            android.util.Log.w("PocketHandheld", "display move: could not start helper, staying on display " + own, e);
            return false;
        }
    }
    @Override protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        // Never trust an exported Activity intent to terminate a running game session: secondary player teardown is
        // acknowledged exclusively over the app-internal unexported Messenger with per-launch id & token.
        noteContinue(intent);
        // Home (or the Continue widget) while our player was still opening: Android ends the player above this view in its
        // task, and the view may never have lost its window, so no native `resumed` follows.
        viewInFront();
    }
    private void webInFront(boolean front) {
        if (!ownsNative) return;
        try { nativeWebInFront(front); }
        catch (Throwable t) { android.util.Log.w("PocketHandheld", "web in front", t); }
    }
    private void viewInFront() {
        if (!ownsNative) return;
        try { nativeViewInFront(HAND_OFFS.get()); }
        catch (Throwable t) { android.util.Log.w("PocketHandheld", "in front", t); }
    }
    private static void noteContinue(Intent intent) {
        if (intent == null) return;
        String path = ContinueFeed.asked(intent.getAction(), intent.getFlags(), intent.getStringExtra(ContinueFeed.EXTRA_PATH));
        if (path != null) { continueAsked = path; android.util.Log.i("PocketHandheld", "continue: asked from the home screen"); }
    }
    /** The asked game's path, once ("" for none): the view checks it against its own list (`continue_feed::pick`). */
    public String takeContinue() {
        String path = continueAsked;
        continueAsked = null;
        return path == null ? "" : path;
    }
    /** The view wrote a new list for the home screen (`continue_feed`): the widget, the shortcuts and the tile follow it. */
    public String continueChanged() {
        ContinueWidget.refresh(getApplicationContext());
        return "";
    }
    private volatile String coverDest;
    private volatile long coverLimit;

    /** Android's photo picker for a game's own cover: no storage permission (Android 11+ with the picker's update, else
     *  the system's image chooser). The chosen picture is copied to `dest` (at most `limit` bytes) on a thread; Rust reads
     *  it and checks it (`covers::custom::from_picture`). The answer comes through nativeCoverPicked. */
    public String pickCover(String dest, String limit) {
        coverDest = dest;
        coverLimit = Long.parseLong(limit);
        runOnUiThread(() -> {
            Intent intent = photoPicker()
                ? new Intent(android.provider.MediaStore.ACTION_PICK_IMAGES).setType("image/*")
                : new Intent(Intent.ACTION_GET_CONTENT).addCategory(Intent.CATEGORY_OPENABLE).setType("image/*");
            try { startActivityForResult(intent, PICK_COVER); }
            catch (android.content.ActivityNotFoundException e) {
                android.util.Log.w("PocketHandheld", "no picture picker", e);
                coverOutcome("no-picker");
            }
        });
        return "";
    }

    private static boolean photoPicker() {
        if (android.os.Build.VERSION.SDK_INT >= 33) return true;
        return android.os.Build.VERSION.SDK_INT >= 30 && android.os.ext.SdkExtensions.getExtensionVersion(android.os.Build.VERSION_CODES.R) >= 2;
    }

    private void coverOutcome(String outcome) {
        try { nativeCoverPicked(outcome); } catch (Throwable t) { android.util.Log.w("PocketHandheld", "cover answer", t); }
    }

    // ---- Pocket Media (android/handheld/media.rs): the folders, the small pictures and the player's start ----

    /** A word of the player (`MediaCore`, lines with `|`), its wish for another title, or that its process is gone. */
    private native void nativeMediaTell(long sid, String what);
    private native void nativeMediaPart(long sid, long n, int index);
    private native void nativeMediaGone(long sid);
    /** Android's folder picker is closed: yes, no, or a fault. */
    private native void nativeMediaPicked(String request, String outcome);

    private final MediaBridge.Answers mediaAnswers = new MediaBridge.Answers() {
        @Override public void tell(long sid, String what) { try { nativeMediaTell(sid, what); } catch (Throwable t) { android.util.Log.w("PocketMedia", "word lost", t); } }
        @Override public void part(long sid, long n, int index) { try { nativeMediaPart(sid, n, index); } catch (Throwable t) { android.util.Log.w("PocketMedia", "wish lost", t); } }
        @Override public void gone(long sid) { try { nativeMediaGone(sid); } catch (Throwable t) { android.util.Log.w("PocketMedia", "end lost", t); } }
    };
    private MediaProbeClient mediaProbe;
    private synchronized MediaProbeClient mediaProbe() {
        if (mediaProbe == null) mediaProbe = new MediaProbeClient(this);
        return mediaProbe;
    }

    public String mediaCanPick() { return Boolean.toString(mediaFiles().canPick()); }
    /** The answer comes through nativeMediaPicked with the same number. */
    public String mediaPick(String request, String kind) {
        runOnUiThread(() -> mediaFiles().pick(this, request, kind, this::nativeMediaPicked));
        return "";
    }
    /** "false" only for a folder that was chosen and that Android doesn't let this app read any more. */
    public String mediaMayRead(String kind) { return Boolean.toString(mediaFiles().mayRead(kind)); }
    public String mediaList(String kind) { return Long.toString(mediaFiles().list(kind)); }
    public String mediaOpen(String kind, String storage, String rel) { return Long.toString(mediaFiles().open(kind, storage, rel)); }
    /** "" while there is no answer; "=" and the answer; "!" and a fault. */
    public String mediaTake(String job, String waitMs) throws InterruptedException {
        return said(mediaFiles().take(Long.parseLong(job), Long.parseLong(waitMs)));
    }
    public String mediaDrop(String job) { mediaFiles().drop(Long.parseLong(job)); return ""; }
    /** A small picture of the picture file `fd`, which is taken over. */
    public String mediaPicture(String fd, String offset, String length) { return Long.toString(mediaProbe().begin(MediaBridge.Slice.of(fd, offset, length))); }
    public String mediaPictureTake(String job, String waitMs) throws InterruptedException {
        return said(mediaProbe().take(Long.parseLong(job), Long.parseLong(waitMs)));
    }
    public String mediaPictureDrop(String job) { mediaProbe().drop(Long.parseLong(job)); return ""; }
    private static String said(String answer) { return answer == null ? "" : answer.startsWith("!") ? answer : "=" + answer; }

    /** Opens the player with its first title (`MediaBridge.Title.of`). The files are taken over in any case. */
    public String mediaStart(String sid, String item, String index, String kind, String atMs, String about,
            String fd, String offset, String length, String besideFd, String besideOffset, String besideLength) {
        MediaBridge.Title first = MediaBridge.Title.of(new String[] {item, index, kind, atMs, about, fd, offset, length, besideFd, besideOffset, besideLength}, mediaFiles().chosen(kind));
        return Boolean.toString(MediaBridge.start(this, mediaAnswers, Long.parseLong(sid), first));
    }
    /** Another title for the player that asked for it with the number `n`. */
    public String mediaTitle(String sid, String n, String item, String index, String kind, String atMs, String about,
            String fd, String offset, String length, String besideFd, String besideOffset, String besideLength) {
        MediaBridge.Title next = MediaBridge.Title.of(new String[] {item, index, kind, atMs, about, fd, offset, length, besideFd, besideOffset, besideLength}, mediaFiles().chosen(kind));
        MediaBridge.title(Long.parseLong(sid), Long.parseLong(n), "", next);
        return "";
    }
    public String mediaNoTitle(String sid, String n, String fault) { MediaBridge.title(Long.parseLong(sid), Long.parseLong(n), fault, null); return ""; }
    public String mediaCommand(String sid, String what) { MediaBridge.command(Long.parseLong(sid), what); return ""; }

    @Override protected void onActivityResult(int request, int result, Intent data) {
        if (request == MediaFiles.PICK_MEDIA_VIDEOS || request == MediaFiles.PICK_MEDIA_MUSIC) {
            mediaFiles().picked(result == RESULT_OK, data, gameFolders(), this::nativeMediaPicked);
            return;
        }
        if (request == ASK_HOME) { android.util.Log.i("PocketHandheld", "home app: Android's question answered " + (result == RESULT_OK ? "yes" : "no")); return; }
        if (request != PICK_COVER) { super.onActivityResult(request, result, data); return; }
        Uri uri = data == null ? null : data.getData();
        if (result != RESULT_OK || uri == null) { coverOutcome("cancelled"); return; }
        String dest = coverDest;
        long limit = coverLimit;
        new Thread(() -> coverOutcome(copyPicture(uri, dest, limit)), "cover-pick").start();
    }

    /** The picture's bytes into `dest`: "picked", or "too-big" past `limit` (nothing is kept then), or "failed". */
    private String copyPicture(Uri uri, String dest, long limit) {
        java.io.File out = new java.io.File(dest);
        try (java.io.InputStream in = getContentResolver().openInputStream(uri); java.io.OutputStream os = new java.io.FileOutputStream(out)) {
            if (in == null) throw new java.io.IOException("no stream");
            byte[] buf = new byte[64 * 1024];
            long total = 0;
            for (int n; (n = in.read(buf)) > 0; ) {
                total += n;
                if (total > limit) { os.close(); out.delete(); return "too-big"; }
                os.write(buf, 0, n);
            }
            android.util.Log.i("PocketHandheld", "cover: picture copied, " + total + " bytes");
            return "picked";
        } catch (Exception e) {
            android.util.Log.w("PocketHandheld", "cover: picture not read", e);
            out.delete();
            return "failed";
        }
    }

    /** The view ends, finished or taken down by Android (a configuration it doesn't follow, memory): what the app keeps is
     *  written, then its process ends, as the app ends on Linux. Its loop does not end with the Activity, and NativeActivity's
     *  onDestroy and any new HandheldActivity in this process would wait for it (an ANR, 12.11.2026). */
    @Override protected void onDestroy() {
        if (second != null) second.destroy();
        if (ownsNative) {
            flushNativeBounded();
            Views.endProcess(this);
        }
        super.onDestroy();
    }

    /** SELECT + START held, "Restart pocket-ui" (`rescue::DialogKind::AndroidLeave`): this view ends as it always ends
     *  (`onDestroy`: written, then the process), and `RestartView` in the main process opens it again once it is gone. */
    public String restartView() {
        runOnUiThread(() -> {
            try {
                startActivity(new Intent(this, RestartView.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_NO_ANIMATION));
            } catch (RuntimeException e) {
                android.util.Log.w("PocketHandheld", "restart: not started, the view stays", e);
                return;
            }
            android.util.Log.i("PocketHandheld", "restart: the view ends and opens again");
            finish();
        });
        return "ok";
    }

    private static final int ASK_HOME = 53;

    /** pocket-ui is Android's Home app now: "true" or "false" (Settings → System → Home app). */
    public String homeAppHeld() {
        try {
            if (android.os.Build.VERSION.SDK_INT >= 29) {
                android.app.role.RoleManager roles = getSystemService(android.app.role.RoleManager.class);
                return Boolean.toString(roles != null && roles.isRoleHeld(android.app.role.RoleManager.ROLE_HOME));
            }
            Intent home = new Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_HOME);
            android.content.pm.ResolveInfo found = getPackageManager().resolveActivity(home, android.content.pm.PackageManager.MATCH_DEFAULT_ONLY);
            return Boolean.toString(found != null && found.activityInfo != null && getPackageName().equals(found.activityInfo.packageName));
        } catch (RuntimeException e) {
            android.util.Log.w("PocketHandheld", "home app: not read", e);
            return "false";
        }
    }

    /** Android's own question "pocket-ui as your Home app?" (Android 10+, the user answers), else (older Android, or pocket-ui
     *  already is the Home app and the row is there to choose another) Android's page of Home apps. Nothing is set by us. */
    public String askHomeApp() {
        final boolean held = "true".equals(homeAppHeld());
        runOnUiThread(() -> {
            try {
                if (android.os.Build.VERSION.SDK_INT >= 29 && !held) {
                    android.app.role.RoleManager roles = getSystemService(android.app.role.RoleManager.class);
                    if (roles != null && roles.isRoleAvailable(android.app.role.RoleManager.ROLE_HOME)) {
                        startActivityForResult(roles.createRequestRoleIntent(android.app.role.RoleManager.ROLE_HOME), ASK_HOME);
                        return;
                    }
                }
                startActivity(new Intent(android.provider.Settings.ACTION_HOME_SETTINGS));
            } catch (RuntimeException e) {
                android.util.Log.w("PocketHandheld", "home app: Android's page didn't open", e);
                try { startActivity(new Intent(android.provider.Settings.ACTION_SETTINGS)); } catch (RuntimeException ignored) {}
            }
        });
        return "";
    }

    /** pocket-ui is off Android's battery optimisation: "true" or "false" (Settings → System → Run in background). The
     *  whole app counts (the player's process too): Android judges an app, not a process. */
    public String batteryExempt() {
        try {
            android.os.PowerManager power = (android.os.PowerManager) getSystemService(POWER_SERVICE);
            return Boolean.toString(power != null && power.isIgnoringBatteryOptimizations(getPackageName()));
        } catch (RuntimeException e) {
            android.util.Log.w("PocketHandheld", "battery optimisation: not read", e);
            return "false";
        }
    }

    /** Android's own question "Let pocket-ui always run in the background?" (the user answers, nothing is set by us; the
     *  normal permission REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, no adb). Already off the optimisation: pocket-ui's own App
     *  info, where its battery use can be set back (Android 15's list of all apps would need scrolling to it); a device
     *  without either: Android's battery optimisation list. B comes back to the row. */
    @android.annotation.SuppressLint("BatteryLife")
    public String askBatteryExempt() {
        final boolean exempt = "true".equals(batteryExempt());
        final Uri self = Uri.parse("package:" + getPackageName());
        runOnUiThread(() -> {
            try {
                startActivity(exempt ? new Intent(android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS, self)
                    : new Intent(android.provider.Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, self));
                return;
            } catch (RuntimeException e) {
                android.util.Log.w("PocketHandheld", "battery optimisation: Android's " + (exempt ? "App info" : "question") + " didn't open", e);
            }
            try { startActivity(new Intent(android.provider.Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)); }
            catch (RuntimeException e) {
                android.util.Log.w("PocketHandheld", "battery optimisation: Android's page didn't open", e);
                try { startActivity(new Intent(android.provider.Settings.ACTION_SETTINGS)); } catch (RuntimeException ignored) {}
            }
        });
        return "";
    }

    private static final int READ_GAMES = 51;
    private static final String ASKED_READ_GAMES = "asked-read-games";
    private native void nativeFilesAnswered(boolean granted);

    /** The answer to the storage question (before Android 11). Its dialog only covers the view, no window is lost, so no
     *  native `resumed` follows: the view is told to look now. */
    @Override public void onRequestPermissionsResult(int request, String[] permissions, int[] results) {
        super.onRequestPermissionsResult(request, permissions, results);
        if (request != READ_GAMES || results.length == 0 || !ownsNative) return;
        getPreferences(0).edit().putBoolean(ASKED_READ_GAMES, true).apply();
        try { nativeFilesAnswered(results[0] == android.content.pm.PackageManager.PERMISSION_GRANTED); }
        catch (Throwable t) { android.util.Log.w("PocketHandheld", "files answered", t); }
    }

    /** The second display of a dual-screen handheld (docs/ANDROID-DUAL-SCREEN.md): the console deck in a Presentation. */
    private SecondDisplay second;

    @Override protected void onStart() {
        super.onStart();
        if (second == null) second = new SecondDisplay(this, this::onSecondaryPlayerEnded);
        second.start();
    }

    private void onSecondaryPlayerEnded(long launchId) {
        try { nativePlayerEnded(launchId); }
        catch (Throwable t) { android.util.Log.w("PocketHandheld", "player ended (" + launchId + ")", t); }
        if (second != null) {
            second.reclaim();
        }
    }

    private void notifyLaunchRoute(long attempt, boolean secondary, long launchId, long handOff, boolean failed, String error) {
        try { nativeLaunchRoute(attempt, secondary, launchId, handOff, failed, error == null ? "" : error); }
        catch (Throwable t) { android.util.Log.w("PocketHandheld", "launch route", t); }
    }

    @Override protected void onStop() {
        if (second != null) second.stop();
        super.onStop();
    }

    /** The view wants the console deck on display `id` (android/handheld/app_android_second.rs). */
    public String secondShow(String id) {
        SecondDisplay s = second;
        try { return s == null ? "not started" : s.show(Integer.parseInt(id)); }
        catch (NumberFormatException e) { return "bad display " + id; }
    }

    /** The shelf takes the pad's keys back from another display's window (android/handheld/app_android_second.rs). */
    public String secondReclaim() {
        SecondDisplay s = second;
        return s == null ? "not started" : s.reclaim();
    }

    /** Another display's window took the pad's keys while this view stayed resumed (Android 10 and later). */
    @Override public void onTopResumedActivityChanged(boolean top) {
        super.onTopResumedActivityChanged(top);
        if (top && second != null && second.session.isActive()) {
            int expectedTask = second.session.activeTaskId();
            DisplayGuard.TaskQuery concrete = expectedTask >= 0 ? queryTaskAlive(expectedTask) : DisplayGuard.TaskQuery.MISSING;
            DisplayGuard.TaskQuery any = expectedTask < 0 ? queryAnyPlayerTask() : DisplayGuard.TaskQuery.MISSING;
            DisplayGuard.TopResumeDecision decision = second.session.onTopResumed(concrete, any);
            if (decision == DisplayGuard.TopResumeDecision.REFOCUS_PLAYER) {
                refocusPlayerTask(expectedTask);
                return;
            }
            if (decision == DisplayGuard.TopResumeDecision.KEEP_DARK) {
                return;
            }
        }
        if (second != null) second.topResumed(top);
    }

    @SuppressWarnings("deprecation")
    private static int taskIdOf(android.app.ActivityManager.RecentTaskInfo info) {
        if (info == null) return -1;
        return android.os.Build.VERSION.SDK_INT >= 29 ? info.taskId : info.id;
    }

    private DisplayGuard.TaskQuery queryTaskAlive(int expectedTaskId) {
        if (expectedTaskId < 0) return DisplayGuard.TaskQuery.MISSING;
        try {
            android.app.ActivityManager am = getSystemService(android.app.ActivityManager.class);
            if (am == null) return DisplayGuard.TaskQuery.FAILED;
            for (android.app.ActivityManager.AppTask task : am.getAppTasks()) {
                android.app.ActivityManager.RecentTaskInfo info = task.getTaskInfo();
                if (info != null && taskIdOf(info) == expectedTaskId) {
                    return DisplayGuard.TaskQuery.ALIVE;
                }
            }
            return DisplayGuard.TaskQuery.MISSING;
        } catch (RuntimeException e) {
            android.util.Log.w("PocketHandheld", "queryTaskAlive", e);
            return DisplayGuard.TaskQuery.FAILED;
        }
    }

    private DisplayGuard.TaskQuery queryAnyPlayerTask() {
        try {
            android.app.ActivityManager am = getSystemService(android.app.ActivityManager.class);
            if (am == null) return DisplayGuard.TaskQuery.FAILED;
            for (android.app.ActivityManager.AppTask task : am.getAppTasks()) {
                android.app.ActivityManager.RecentTaskInfo info = task.getTaskInfo();
                if (info != null && info.topActivity != null && PlayerActivity.class.getName().equals(info.topActivity.getClassName())) {
                    return DisplayGuard.TaskQuery.ALIVE;
                }
            }
            return DisplayGuard.TaskQuery.MISSING;
        } catch (RuntimeException e) {
            android.util.Log.w("PocketHandheld", "queryAnyPlayerTask", e);
            return DisplayGuard.TaskQuery.FAILED;
        }
    }

    /** Whether a tracked secondary-display `PlayerActivity` session is active (awaiting confirmed teardown or process death). */
    public String isPlayerRunning() {
        SecondDisplay s = second;
        if (s != null && s.session.isActive()) {
            return "true";
        }
        return Boolean.toString(queryAnyPlayerTask() == DisplayGuard.TaskQuery.ALIVE);
    }

    /** Moves the tracked secondary-display `PlayerActivity` task back to front so an accidental tap on the darkened top
     *  display never steals gamepad focus from the game on the lower screen. */
    private void refocusPlayerTask(int expectedTaskId) {
        try {
            android.app.ActivityManager am = getSystemService(android.app.ActivityManager.class);
            if (am == null) return;
            for (android.app.ActivityManager.AppTask task : am.getAppTasks()) {
                android.app.ActivityManager.RecentTaskInfo info = task.getTaskInfo();
                if (info == null) continue;
                boolean match = expectedTaskId >= 0
                    ? taskIdOf(info) == expectedTaskId
                    : (info.topActivity != null && PlayerActivity.class.getName().equals(info.topActivity.getClassName()));
                if (match) {
                    task.moveToFront();
                    android.util.Log.i("PocketHandheld", "second display: returned pad focus to lower-screen player (task " + taskIdOf(info) + ")");
                    return;
                }
            }
        } catch (RuntimeException e) {
            android.util.Log.w("PocketHandheld", "second display: could not refocus lower-screen player", e);
        }
    }

    /** The view wants no deck. */
    public String secondHide() {
        SecondDisplay s = second;
        return s == null ? "" : s.hide();
    }

    /** The display the next game opens on, -1 for where Android puts it. */
    public String secondGame(String id) {
        SecondDisplay s = second;
        try { return s == null ? "" : s.game(Integer.parseInt(id)); }
        catch (NumberFormatException e) { return "bad display " + id; }
    }

    /** What the next game hands its lower display for While playing (src/lower_reading.rs, `Reading::strings` then
     *  `Reading::colours` then the translated `LABELS`, one per line): kept until the next game's. */
    public String secondPlayerReading(String manual, String boxBack, String note, String title, String info, String controls,
            String achievements, String map, String maps, String guideFiles, String bookmark, String gameKey,
            String bg, String fg, String accent, String labels) {
        SecondDisplay s = second;
        if (s == null) return "";
        try {
            s.playerReading(new String[] {manual, boxBack, note, title, info, controls, achievements, map, maps, guideFiles, bookmark, gameKey},
                new int[] {Integer.parseInt(bg), Integer.parseInt(fg), Integer.parseInt(accent)}, labels);
            return "";
        } catch (NumberFormatException e) { return "bad colours"; }
    }

    /** Our player's lower display for the next game: display `id` (-1: none), `mode` (lower_deck::Mode) and the paused
     *  deck's file (android/handheld/app_android_second.rs). */
    public String secondPlayer(String id, String mode, String picture) {
        SecondDisplay s = second;
        try { return s == null ? "" : s.player(Integer.parseInt(id), mode, picture); }
        catch (NumberFormatException e) { return "bad display " + id; }
    }

    /** A game's Activity: tries the chosen secondary display on a cloned intent (leaving `baseIntent` untouched);
     *  any pre-check rejection or runtime `startActivity` error falls back cleanly to a complete normal top-display
     *  launch with `PlayerSecond` prepared and reports the actual display/task result (or double failure) of the start
     *  `attempt` to Rust. */
    @Override protected void startGame(long attempt, Intent baseIntent) {
        long handOff = HAND_OFFS.incrementAndGet();
        SecondDisplay.SecondaryLaunch sec = second == null ? null : second.prepareSecondaryLaunch(baseIntent);
        if (sec != null) {
            try {
                startActivity(sec.intent, sec.options);
                notifyLaunchRoute(attempt, sec.ours, sec.ticket != null ? sec.ticket.launchId : 0L, handOff, false, "");
                return;
            } catch (RuntimeException e) {
                android.util.Log.w("PocketHandheld", "second display: launch on target display failed, preparing complete top-screen fallback", e);
                if (second != null) second.launchAborted(sec.ticket);
            }
        }
        Intent topIntent = new Intent(baseIntent);
        if (second != null) second.prepareTopLaunch(topIntent);
        try {
            startActivity(topIntent);
            notifyLaunchRoute(attempt, false, 0L, handOff, false, "");
        } catch (RuntimeException e) {
            android.util.Log.w("PocketHandheld", "second display: top-screen launch failed", e);
            if (second != null) second.launchFailedCleanup();
            notifyLaunchRoute(attempt, false, 0L, handOff, true, e.getMessage() == null ? e.getClass().getSimpleName() : e.getMessage());
            throw e;
        }
    }

    /** Package changes since boot, including changes while the native window was starting. */
    public String packageGeneration() {
        if (android.os.Build.VERSION.SDK_INT < 26) return "";
        android.content.pm.ChangedPackages changes = getPackageManager().getChangedPackages(0);
        return Integer.toString(changes == null ? 0 : changes.getSequenceNumber());
    }

    @Override protected void onResume() {
        super.onResume();
        if (second != null) second.resumed(true);
        webInFront(true);
        viewInFront();
        // A game in another emulator app ended (Android extras: our pause menu is only over our games, PadWatch). Not while a
        // start is on its way: its note may just have been written.
        if (!launchUnderway()) Extras.gameEnded(this);
    }

    @Override protected void onPause() {
        if (second != null) second.resumed(false);
        webInFront(false);
        super.onPause();
    }

    /** "Read your games" is a sheet of the view itself (src/app_android_files.rs), no Android dialog: its A asks Android
     *  here. From Android 11 Android's own page for All files access (that page can't be ours), before it the storage
     *  permission. Back in front, the view looks again and the sheet goes once the access is there. */
    public String askFilesAccess() {
        runOnUiThread(() -> {
            if (android.os.Build.VERSION.SDK_INT >= 30) {
                // Android TV and some boxes have neither page: the view stays on its sheet instead of the app closing
                // (the second startActivity threw out of the UI thread before, docs/ANDROID-TV.md).
                try { startActivity(new Intent(android.provider.Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, Uri.parse("package:" + getPackageName()))); }
                catch (RuntimeException e) {
                    try { startActivity(new Intent(android.provider.Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION)); }
                    catch (RuntimeException none) { android.util.Log.w("PocketHandheld", "files access: Android has no page for All files access", none); }
                }
            } else if (FileAccess.onlyInSettings(getPreferences(0).getBoolean(ASKED_READ_GAMES, false),
                    shouldShowRequestPermissionRationale(android.Manifest.permission.READ_EXTERNAL_STORAGE))) {
                try { startActivity(new Intent(android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:" + getPackageName()))); }
                catch (RuntimeException e) { android.util.Log.w("PocketHandheld", "files access: no settings page for the app", e); }
            } else requestPermissions(new String[] { android.Manifest.permission.READ_EXTERNAL_STORAGE, android.Manifest.permission.WRITE_EXTERNAL_STORAGE }, READ_GAMES);
        });
        return "";
    }

}
