package xyz.pocketui.app;

import android.app.NativeActivity;
import android.app.AlertDialog;
import android.content.Intent;
import android.content.ClipData;
import android.content.Context;
import android.database.Cursor;
import android.net.Uri;
import android.os.Bundle;
import android.provider.DocumentsContract;
import android.media.AudioManager;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import org.json.JSONArray;
import org.json.JSONObject;
import java.io.*;
import java.net.*;
import java.util.*;

/** Framework I/O only: the Rust library owns matching, drawing and navigation. The base of the app's one view
 *  (HandheldActivity, libpocket_handheld), which loads its native library and names its native methods itself (JNI binds
 *  a native method by its class's name). The Rust side calls these methods by name (`platform::android::strings`). */
abstract class PocketBase extends NativeActivity {
    /** An emulator app's official page (src/android_first_start.rs APP_DOWNLOADS, checked there) in the browser: the first
     *  start names where an app comes from, pocket-ui downloads and installs nothing itself. Only https pages. */
    public String openPage(String url) {
        if (url == null || !url.startsWith("https://")) return "Not a page";
        runOnUiThread(() -> {
            try { startActivity(new android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(url)).addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK)); }
            catch (RuntimeException e) { android.util.Log.w("PocketMvp", "no browser for " + url, e); }
        });
        return "";
    }
    private static final int PICK_TREE = 41, SAVES_OUT = 42, SAVES_IN = 43;
    private static final String TAG = "PocketMvp";
    /** A big game's copy bar comes once the start's picture is over (`insert_scene`: the medium is in by 1.2 s, the fade ends at 1.6 s): a window over it hides the console and the case going in. A copy done sooner shows none. */
    private static final long COPY_BAR_AFTER_MS = 1700;
    private final StickKeys stickKeys = new StickKeys();
    /** Suppresses duplicate OnBackInvokedCallback firing after a physical KEYCODE_BACK press on Android 14+. */
    private final BackDedupe backDedupe = new BackDedupe();
    private volatile boolean audioFocus;
    private android.media.AudioFocusRequest focusRequest;

    protected abstract boolean nativeBack();
    protected abstract void nativeConfigurationChanged();
    /** API 34+ back callback isolated in its own class so API 28-33 never loads OnBackAnimationCallback. */
    static final class BackCallback34 {
        private BackCallback34() {}
        static void register(android.app.Activity activity, BackDedupe dedupe, Runnable onInvoked) {
            register(activity, dedupe::onGestureProgress, onInvoked);
        }
        static void register(android.app.Activity activity, Runnable onProgress, Runnable onInvoked) {
            activity.getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT,
                new android.window.OnBackAnimationCallback() {
                    @Override public void onBackProgressed(android.window.BackEvent backEvent) {
                        onProgress.run();
                    }
                    @Override public void onBackInvoked() {
                        onInvoked.run();
                    }
                }
            );
        }
    }

    private void backRequested(){
        if(!backDedupe.launcherCallback(android.os.SystemClock.uptimeMillis())){
            android.util.Log.i(TAG,"launcher system back suppressed (duplicate of physical key)");
            return;
        }
        android.util.Log.i(TAG,"launcher system back");
        nativeBack();
    }
    private volatile String metrics = "1,1,0,0,0,0,0";
    private String displaySeen = "";
    /** Where the window may go round a camera hole (Android 9+); the view (`HandheldActivity`) chooses. */
    protected int cutoutMode() { return android.view.WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES; }
    @Override protected void onCreate(Bundle saved) {
        ShippedFonts.install(this); // before the native code: it looks for files/fonts once (text_fallback::shipped_dir)
        super.onCreate(saved);
        deviceControls(); // before the first picture: a handheld starts the long way round
        setVolumeControlStream(AudioManager.STREAM_MUSIC);
        android.view.Window window = getWindow();
        if (android.os.Build.VERSION.SDK_INT >= 28) {
            android.view.WindowManager.LayoutParams attrs = window.getAttributes();
            attrs.layoutInDisplayCutoutMode = cutoutMode();
            window.setAttributes(attrs);
        }
        if (android.os.Build.VERSION.SDK_INT >= 30) window.setDecorFitsSystemWindows(false);
        window.getDecorView().setOnApplyWindowInsetsListener((view, insets) -> {
            int[] safe=SafeInsets.read(this,insets,false);
            String next=getResources().getDisplayMetrics().density+","+getResources().getConfiguration().fontScale+","+safe[0]+","+safe[1]+","+safe[2]+","+safe[3]+","+(statusBarShown(view,insets)?1:0);
            String display=displayDensity(); // another display or panel density: the handheld view's type millimetres
            if(!next.equals(metrics)||!display.equals(displaySeen)){metrics=next;displaySeen=display;nativeConfigurationChanged();}
            return insets;
        });
        if(android.os.Build.VERSION.SDK_INT>=34)BackCallback34.register(this,backDedupe,this::backRequested);
        else if(android.os.Build.VERSION.SDK_INT>=33)getOnBackInvokedDispatcher().registerOnBackInvokedCallback(android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT,this::backRequested);
        immersive();
        Awake.window(this); // the screen stays on while a download runs
        UpdateInstaller.awake = on -> { if (on) Awake.begin(); else Awake.end(); };
    }
    /** Android's own status bar is on screen (not the immersive mode this launcher asks for): the launcher's clock stays out then. */
    @SuppressWarnings("deprecation") private static boolean statusBarShown(android.view.View view, android.view.WindowInsets insets) {
        if (android.os.Build.VERSION.SDK_INT >= 30) return insets.isVisible(android.view.WindowInsets.Type.statusBars());
        return insets.getSystemWindowInsetTop() > 0 && (view.getWindowSystemUiVisibility() & android.view.View.SYSTEM_UI_FLAG_FULLSCREEN) == 0;
    }
    /** The display this Activity is on in one line, "xdpi,ydpi,densityDpi,width,height,physicalWidth,physicalHeight,presentation"
     *  (type_scale::AndroidDisplay): the panel's pixels an inch as its maker reports them, the density class, its whole size in
     *  pixels as it is turned now, the panel's own pixels (its largest mode; another size: a lowered resolution) and 1 for an
     *  external display (Display.FLAG_PRESENTATION on a display other than the built-in one: HDMI, a cast). The handheld view sizes its type in that display's
     *  millimetres (the TrimUI Brick's, as pocket-ui OS on every handheld). */
    @SuppressWarnings("deprecation") public String displayDensity() { return displayDensityOf(this); }
    /** Shared by `PocketBase` and `PlayerActivity` so the player sizes its pause menu in the display's millimetres too. */
    @SuppressWarnings("deprecation") static String displayDensityOf(android.app.Activity activity) {
        android.util.DisplayMetrics m = new android.util.DisplayMetrics();
        android.view.Display display = android.os.Build.VERSION.SDK_INT >= 30 ? activity.getDisplay() : null;
        if (display == null) display = activity.getWindowManager().getDefaultDisplay();
        display.getRealMetrics(m);
        // The panel's own pixels: its largest mode (a lowered resolution may be the active mode itself).
        android.view.Display.Mode panel = display.getMode();
        for (android.view.Display.Mode mode : display.getSupportedModes()) {
            if ((long) mode.getPhysicalWidth() * mode.getPhysicalHeight() > (long) panel.getPhysicalWidth() * panel.getPhysicalHeight()) panel = mode;
        }
        // The built-in screen is never external (Android 16 lets built-in panels carry FLAG_PRESENTATION too).
        int presentation = display.getDisplayId() != android.view.Display.DEFAULT_DISPLAY && (display.getFlags() & android.view.Display.FLAG_PRESENTATION) != 0 ? 1 : 0;
        return m.xdpi + "," + m.ydpi + "," + m.densityDpi + "," + m.widthPixels + "," + m.heightPixels + "," + panel.getPhysicalWidth() + "," + panel.getPhysicalHeight() + "," + presentation;
    }
    /** The view moved to another display or a display changed without new insets: the change check runs again (the insets
     *  listener compares `displayDensity`). */
    private void recheckDisplay() { getWindow().getDecorView().requestApplyInsets(); }
    private final android.hardware.display.DisplayManager.DisplayListener displays = new android.hardware.display.DisplayManager.DisplayListener() {
        @Override public void onDisplayAdded(int id) { recheckDisplay(); }
        @Override public void onDisplayRemoved(int id) { recheckDisplay(); }
        @Override public void onDisplayChanged(int id) { recheckDisplay(); }
    };
    /** A move between two displays of the same configuration reaches no callback: while the view is started the display it
     *  is on is read every 2 s (`displayDensity`, the Activity's own display on every API level) and a reading other than
     *  the last one checked runs the check. */
    private final android.os.Handler displayWatch = new android.os.Handler(android.os.Looper.getMainLooper());
    private final Runnable displayTick = new Runnable() { @Override public void run() {
        if (!displayDensity().equals(displaySeen)) recheckDisplay();
        displayWatch.postDelayed(this, 2000);
    } };
    @Override protected void onStart() {
        super.onStart();
        ((android.hardware.display.DisplayManager) getSystemService(DISPLAY_SERVICE)).registerDisplayListener(displays, null);
        recheckDisplay();
        displayWatch.removeCallbacks(displayTick);
        displayWatch.postDelayed(displayTick, 2000);
    }
    @Override protected void onStop() {
        displayWatch.removeCallbacks(displayTick);
        ((android.hardware.display.DisplayManager) getSystemService(DISPLAY_SERVICE)).unregisterDisplayListener(displays);
        super.onStop();
    }
    /** The status corner's facts in one line, "is24,hour,minute,percent,charging" (phone_corner.rs): the system's 12/24-hour choice, the local time, the battery from the sticky ACTION_BATTERY_CHANGED (no permission, no receiver). percent is -1 without a battery. */
    public String statusCorner() {
        boolean is24 = android.text.format.DateFormat.is24HourFormat(this);
        java.util.Calendar now = java.util.Calendar.getInstance();
        int percent = -1, charging = 0;
        Intent battery = registerReceiver(null, new android.content.IntentFilter(Intent.ACTION_BATTERY_CHANGED));
        if (battery != null && battery.getBooleanExtra(android.os.BatteryManager.EXTRA_PRESENT, true)) {
            int level = battery.getIntExtra(android.os.BatteryManager.EXTRA_LEVEL, -1), scale = battery.getIntExtra(android.os.BatteryManager.EXTRA_SCALE, -1);
            if (level >= 0 && scale > 0) percent = Math.min(100, level * 100 / scale);
            charging = battery.getIntExtra(android.os.BatteryManager.EXTRA_STATUS, -1) == android.os.BatteryManager.BATTERY_STATUS_CHARGING ? 1 : 0;
        }
        return (is24 ? 1 : 0) + "," + now.get(java.util.Calendar.HOUR_OF_DAY) + "," + now.get(java.util.Calendar.MINUTE) + "," + percent + "," + charging;
    }
    @SuppressWarnings("deprecation") private void immersive() {
        getWindow().getDecorView().setSystemUiVisibility(5894 | 1024 | 512 | 256);
        if (android.os.Build.VERSION.SDK_INT >= 30) {
            android.view.WindowInsetsController controller = getWindow().getInsetsController();
            if (controller != null) {
                controller.hide(android.view.WindowInsets.Type.systemBars());
                controller.setSystemBarsBehavior(android.view.WindowInsetsController.BEHAVIOR_DEFAULT);
            }
        }
    }
    @Override public void onWindowFocusChanged(boolean focused) {
        super.onWindowFocusChanged(focused); if (focused) { immersive(); recheckDisplay(); }
    }
    @Override public boolean dispatchKeyEvent(KeyEvent event){
        // An F-key our pause menu meant for another emulator does nothing on the shelf (EmulatorKeys.strayEmulatorKey); the
        // native view maps no F-key either (app_android.rs).
        if(EmulatorKeys.strayEmulatorKey(event.getKeyCode(),event.getDeviceId()))return true;
        // NativeActivity can finish on an unhandled physical Back before its legacy callback runs.
        // Consume both halves here and record the timestamp so Android 14+'s OnBackInvokedCallback does not fire a duplicate.
        if(event.getKeyCode()==KeyEvent.KEYCODE_BACK){
            int action=event.getAction();
            if((action==KeyEvent.ACTION_DOWN || action==KeyEvent.ACTION_UP)
                && backDedupe.launcherKey(android.os.SystemClock.uptimeMillis(),action==KeyEvent.ACTION_DOWN,event.getRepeatCount(),event.isCanceled())){
                android.util.Log.i(TAG,"launcher physical back");
                nativeBack();
            }
            return true;
        }
        // A pad that sends its D-pad as keys and as a hat: the hat made this press already.
        int action=event.getAction();
        if((action==KeyEvent.ACTION_DOWN||action==KeyEvent.ACTION_UP)&&!stickKeys.key(event.getDeviceId(),event.getKeyCode(),action==KeyEvent.ACTION_DOWN))return true;
        return super.dispatchKeyEvent(event);
    }
    /** The keys made of a hat or stick, under the number of the pad they come from; past the check above, which is for a pad's own. */
    private void sendStickKeys(StickKeys.Key[] made){
        long now=android.os.SystemClock.uptimeMillis();
        for(StickKeys.Key k:made)super.dispatchKeyEvent(new KeyEvent(now,now,k.down?KeyEvent.ACTION_DOWN:KeyEvent.ACTION_UP,k.code,0,0,k.device,0,0,InputDevice.SOURCE_JOYSTICK));
    }
    /** A pad went away: the native view lets go of the directions it held. */
    protected abstract void nativePadGone();
    private final android.hardware.input.InputManager.InputDeviceListener padListener=new android.hardware.input.InputManager.InputDeviceListener(){
        @Override public void onInputDeviceAdded(int id){}
        @Override public void onInputDeviceChanged(int id){}
        @Override public void onInputDeviceRemoved(int id){sendStickKeys(stickKeys.forget(id));nativePadGone();}
    };
    @Override public void onBackPressed(){backRequested();}
    public String updateRead(String url, String limit) { return UpdateInstaller.get(this).read(url, limit); }
    public String updateStart(String request) { return UpdateInstaller.get(this).start(this, request); }
    public String updateStatus() { return UpdateInstaller.get(this).status(); }
    public String updateCancel() { return UpdateInstaller.get(this).cancel(); }
    public String updateChannel() { return UpdateInstaller.channel(this); }
    public String updateNotice() { return UpdateInstaller.get(this).takeInstalledVersion(); }
    @Override protected void onNewIntent(Intent intent){super.onNewIntent(intent);setIntent(intent);}
    /** Where a diagnostic launch leaves its audio capture: the app's own folder on shared storage, which adb reads without root. */
    public String diagnosticsPath(){java.io.File shared=getExternalFilesDir(null);return shared==null?"":shared.getAbsolutePath();}
    public String diagnosticAudio() { return Boolean.toString(getIntent().getBooleanExtra("diagnosticAudio",false)); }
    public String diagnosticAudioSeconds(){return Integer.toString(Math.max(1,Math.min(240,getIntent().getIntExtra("diagnosticAudioSeconds",30))));}
    public String batterySaver(){return Boolean.toString(((android.os.PowerManager)getSystemService(POWER_SERVICE)).isPowerSaveMode());}
    @Override public void onConfigurationChanged(android.content.res.Configuration config){super.onConfigurationChanged(config);getWindow().getDecorView().requestApplyInsets();}
    public String language() { return Locale.getDefault().getLanguage(); }
    /** Android TV or Google TV: "true" or "false" (the handheld view's TV mode, src/tv_mode.rs). */
    public String isTelevision() { return Boolean.toString(Tv.isTelevision(this)); }
    private static CoreDownloads coreDownloads;
    private synchronized CoreDownloads coreDownloads(){if(coreDownloads==null)coreDownloads=new CoreDownloads(getApplicationContext());return coreDownloads;}
    public String coreOffers() throws Exception {try(InputStream in=getAssets().open("core-downloads.json");ByteArrayOutputStream out=new ByteArrayOutputStream()){byte[] b=new byte[16384];int n;while((n=in.read(b))!=-1)out.write(b,0,n);return out.toString("UTF-8");}}
    /** assets/licences/CORES.tsv: id, systems, licence, upstream, commit, apk|download, patches. Empty when it cannot be read (the page says so). */
    public String licenceList(){try(InputStream in=getAssets().open("licences/CORES.tsv");ByteArrayOutputStream out=new ByteArrayOutputStream()){byte[] b=new byte[16384];int n;while((n=in.read(b))!=-1)out.write(b,0,n);return out.toString("UTF-8");}catch(Exception e){return "";}}
    /** The system download channel: an intent's address (tests), else the one built into the APK (assets/core-channel.url, from android/core-channel.url). Empty: no public channel yet. */
    public String coreCatalogUrl(){String url=getIntent().getStringExtra("coreCatalogUrl");if(url!=null&&!url.isEmpty())return url;
        try(InputStream in=getAssets().open("core-channel.url");ByteArrayOutputStream out=new ByteArrayOutputStream()){byte[] b=new byte[1024];int n;while((n=in.read(b))!=-1)out.write(b,0,n);
            for(String line:out.toString("UTF-8").split("\n")){String t=line.trim();if(!t.isEmpty()&&!t.startsWith("#"))return t;}}catch(Exception e){}
        return "";}
    public String coreRead(String url){try{return "OK\n"+coreDownloads().read(url);}catch(Exception e){return "ERR\n"+e.getMessage();}}
    public String coreFetch(String url,String hash,String size){try{return "OK\n"+coreDownloads().fetch(url,hash,size);}catch(Exception e){return "ERR\n"+e.getMessage();}}
    public String coreBegin(){return coreDownloads().begin();}
    public String coreProgress(){return coreDownloads().progress();}
    public String corePath(String core){
        if(!core.matches("[a-z][a-z0-9_]{0,39}"))return "";
        // The APK's core first: a copy downloaded before the core came into the APK is never used (and is retired at start).
        File installed=new File(getFilesDir(),"android-cores/"+core+"/lib"+core+"_libretro.so");
        File bundled=new File(getApplicationInfo().nativeLibraryDir,"lib"+core+"_libretro.so");
        return bundled.isFile()?bundled.getAbsolutePath():installed.isFile()?installed.getAbsolutePath():"";
    }
    /** "true" when the APK carries this core's library (`android_cores::retire_bundled`). */
    public String coreBundled(String core){
        return Boolean.toString(core.matches("[a-z][a-z0-9_]{0,39}")&&new File(getApplicationInfo().nativeLibraryDir,"lib"+core+"_libretro.so").isFile());
    }
    public String dataPath() { return getFilesDir().getAbsolutePath(); }
    /** The folders picked with Android's folder picker, kept in the file the Mobile view kept them in before 0.9.1 (its
     *  Activity's own preferences, `getPreferences`): a player who picked folders there finds them here, and the grants
     *  Android keeps for the app are the same (src/android_handheld/picked.rs reads them through `selectedRoots`). Android
     *  names that file by the Activity's class without the app's package ("PocketActivity" in xyz.pocketui.app), and by the
     *  whole class in a copy under another package (a test install beside the app). */
    private android.content.SharedPreferences folderPrefs() {
        String mobile = "xyz.pocketui.app.PocketActivity", pkg = getPackageName();
        return getSharedPreferences(mobile.startsWith(pkg + ".") ? mobile.substring(pkg.length() + 1) : mobile, MODE_PRIVATE);
    }
    /** Ordered roots; upgrade the original single-root preference without touching its grant. */
    private synchronized JSONArray roots() {
        String saved = folderPrefs().getString("trees", "");
        if (!saved.isEmpty()) {
            try { return new JSONArray(saved); }
            catch (org.json.JSONException e) { android.util.Log.w(TAG, "Invalid saved roots; recovering original selection", e); }
        }
        JSONArray roots = new JSONArray();
        String legacy = folderPrefs().getString("tree", "");
        if (!legacy.isEmpty()) roots.put(legacy);
        if (!folderPrefs().edit().putString("trees", roots.toString()).commit())
            android.util.Log.w(TAG, "Could not persist root migration; original selection remains intact");
        return roots;
    }
    public String selectedRoots() { return roots().toString(); }
    private static List<String> strings(JSONArray of) {
        List<String> all = new ArrayList<>();
        for (int i = 0; i < of.length(); i++) all.add(of.optString(i));
        return all;
    }
    /** The games' folders, for the media folders' rights ({@link MediaFiles#giveBack}). */
    protected final List<String> gameFolders() { return strings(roots()); }
    private MediaFiles mediaFiles;
    protected final synchronized MediaFiles mediaFiles() {
        if (mediaFiles == null) mediaFiles = new MediaFiles(this);
        return mediaFiles;
    }
    public String deviceControls() {
        String controls = "touch";
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice device = InputDevice.getDevice(id);
            if (device == null || device.isVirtual()) continue;
            int source = device.getSources();
            if ((source & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD
                    || (source & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK) controls = "controller";
        }
        orientFor(controls.equals("controller"));
        return controls;
    }
    private volatile int orientation = android.content.pm.ActivityInfo.SCREEN_ORIENTATION_FULL_SENSOR;
    private volatile boolean setupUpright, lastController;
    /** The first start is on ("true") or done: a phone stands upright while it is on (`orientFor`). */
    public String setupUpright(String on) {
        setupUpright = "true".equals(on);
        orientFor(lastController);
        return "";
    }
    /**
     * With a controller the picture stays the long way round, either way up. A handheld's own pad counts (Android calls
     * it external too): its panel is an upright one, and following the sensor turned the app upright on an Odin 2 Mini
     * whenever it stood on its side, with Android's auto-rotate off. A phone without a pad still turns freely.
     */
    private void orientFor(boolean controller) {
        lastController = controller;
        // A phone without a pad during the first start: upright, its pages are made for it (the r/EmulationOnAndroid video
        // showed them on their side, 18.11.2026). A tablet still turns freely.
        // A square panel (the RG Rotate) follows the system's turn instead (`Orientation`).
        boolean phone = getResources().getConfiguration().smallestScreenWidthDp < 600;
        int wanted = Orientation.wanted(controller, setupUpright, phone, Orientation.squareDisplay(this));
        if (wanted == orientation) return;
        orientation = wanted;
        runOnUiThread(() -> setRequestedOrientation(wanted));
    }
    /** The radio can be scanning or associating before the app can see any interface. */
    public String wifiRadioState() {
        try {
            android.net.wifi.WifiManager wifi = getApplicationContext().getSystemService(android.net.wifi.WifiManager.class);
            if (wifi != null) {
                switch (wifi.getWifiState()) {
                    case android.net.wifi.WifiManager.WIFI_STATE_ENABLED: return "enabled";
                    case android.net.wifi.WifiManager.WIFI_STATE_ENABLING: return "enabling";
                }
            }
        } catch (RuntimeException unavailable) {
            // No Wi-Fi service or access to it on this device.
        }
        return "off";
    }

    public String unmeteredWifi() {
        // The download rule shared with app updates and cores (NetworkRule).
        return Boolean.toString(NetworkRule.network(this) != null);
    }
    /** The web companion's home networks (NetworkRule.lanLinks): Wi-Fi or Ethernet by Android's word, never mobile data
     *  or a VPN's tunnel. Asked from the companion's own thread. */
    public String lanLinks() {
        return NetworkRule.lanLinks(this);
    }
    public String librarySelection() {
        return folderPrefs().getString("tree", "") + "\n" + folderPrefs().getInt("revision", 0);
    }
    public String chooseFolder() {
        return chooseFolderAt(folderPrefs().getString("tree", ""));
    }
    /** The folder picker, opened at `at` (a games folder the first start found, src/android_first_start.rs; "" Android's
     *  own start): "Use this folder" takes it. */
    public String chooseFolderAt(String at) {
        folderTrouble = "";
        runOnUiThread(() -> {
            Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
            // Write as well: the saves' copies go into a folder of their own in this one (src/save_copy.rs). Reading is what matters most.
            intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION);
            if (at != null && !at.isEmpty()) intent.putExtra(DocumentsContract.EXTRA_INITIAL_URI, Uri.parse(at));
            // Android TV and some boxes have no folder picker: the view stays as it is instead of the app closing, and says so.
            try { startActivityForResult(intent, PICK_TREE); }
            catch (android.content.ActivityNotFoundException | SecurityException e) {
                folderTrouble = "no-picker";
                android.util.Log.w(TAG, "folder picker: Android has none", e);
            }
        });
        return "";
    }
    private volatile String folderTrouble = "", listingTrouble = "";
    /** Why the folder picker gave the view no folder, once: "no-picker", "cancelled" or "refused" (Android gave no lasting
     *  access). "" when nothing went wrong. The view has the sentences (src/app_android_files.rs). */
    public synchronized String folderTrouble() { String word = folderTrouble; folderTrouble = ""; return word; }
    /** Why the last `scanLibrary` failed, where the view can say more than that: "big" (more than MAX_ENTRIES), else "". */
    public String listingTrouble() { return listingTrouble; }
    @Override protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request == UpdateInstaller.ALLOW_INSTALL) { UpdateInstaller.get(this).permissionResult(this); return; }
        if (request == SAVES_OUT || request == SAVES_IN) { savesPicked(request, result, data); return; }
        if (request != PICK_TREE) return;
        if (result != RESULT_OK || data == null || data.getData() == null) {
            folderTrouble = result == RESULT_OK ? "refused" : "cancelled";
            return;
        }
        Uri tree = data.getData();
        try {
            int flags = data.getFlags() & (Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
            if ((flags & Intent.FLAG_GRANT_READ_URI_PERMISSION) == 0) throw new SecurityException("The folder did not grant read access");
            getContentResolver().takePersistableUriPermission(tree, flags);
            android.util.Log.i(TAG, "folder grant: " + ((flags & Intent.FLAG_GRANT_WRITE_URI_PERMISSION) != 0 ? "read and write" : "read only"));
            JSONArray roots = roots();
            boolean exists = false;
            for (int i = 0; i < roots.length(); i++) if (tree.toString().equals(roots.getString(i))) exists = true;
            if (!exists) roots.put(tree.toString());
            // Add atomically, retaining all older persisted permissions. Cancelling changes nothing.
            if (!folderPrefs().edit().putString("tree", tree.toString()).putString("trees", roots.toString())
                    .putInt("revision", folderPrefs().getInt("revision", 0) + 1).commit())
                throw new IOException("Could not save the folder selection");
            android.util.Log.i(TAG, "persisted tree=" + tree);
        } catch (Exception e) { folderTrouble = "refused"; error("Folder unavailable", e); }
    }
    // Settings → Saves. What goes into the zip and where its files land is Rust's plan (src/save_transfer.rs).
    private final SavesTransfer saves = new SavesTransfer();
    private volatile String savesPlan = "";
    /** Settings → Report a problem (`ReportSupport`): the device, the app's log, and the two ways out of the app. */
    public String deviceReport() { return ReportSupport.device(this); }
    public String recentLog() { return ReportSupport.log(this); }
    public String shareReport(String text, String title) { return ReportSupport.share(this, text, title); }
    public String copyReport(String text, String title) { return ReportSupport.copy(this, text); }
    public String localDay() { return Long.toString(java.time.LocalDate.now().toEpochDay()); }
    /** What the export or import on its way has come to; said once. Empty while it is still going. */
    public String savesStatus() { return saves.takeStatus(); }
    /** Also when an import has ended: from here on the picked file is not needed any more. */
    public String savesCancel() { saves.cancel(); return ""; }
    public String exportSaves(String plan, String name) {
        savesPlan = plan; saves.say("");
        runOnUiThread(() -> {
            Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("application/zip").putExtra(Intent.EXTRA_TITLE, name);
            try { startActivityForResult(intent, SAVES_OUT); }
            catch (android.content.ActivityNotFoundException e) { android.util.Log.w(TAG, "No file picker", e); saves.say("export-failed"); }
        });
        return "";
    }
    public String importSaves() {
        saves.pick();
        runOnUiThread(() -> {
            Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*")
                .putExtra(Intent.EXTRA_MIME_TYPES, new String[]{"application/zip", "application/x-zip-compressed", "application/octet-stream"});
            try { startActivityForResult(intent, SAVES_IN); }
            catch (android.content.ActivityNotFoundException e) { android.util.Log.w(TAG, "No file picker", e); saves.say("import-failed"); }
        });
        return "";
    }
    private void savesPicked(int request, int result, Intent data) {
        if (result != RESULT_OK || data == null || data.getData() == null) { saves.say("cancelled"); return; }
        Uri uri = data.getData();
        if (request == SAVES_OUT) new Thread(saves.write(getContentResolver(), uri, savesPlan), "saves-export").start();
        else new Thread(saves.list(getContentResolver(), uri), "saves-list").start();
    }
    /** After the page's answer: unpack what the plan takes. Asked again, the same picked file is unpacked again. */
    public String importApply(String plan) {
        new Thread(saves.unpack(getContentResolver(), getFilesDir(), plan), "saves-import").start();
        return "";
    }
    // Copies of the saves in the chosen folder (src/save_copy.rs decides, SaveCopy.java moves the bytes). Worker threads only.
    private final Map<String, SaveCopy> copyStores = new HashMap<>();
    private synchronized SaveCopy copyStore(String root) {
        SaveCopy store = copyStores.get(root);
        if (store == null) copyStores.put(root, store = new SaveCopy(getContentResolver(), root));
        return store;
    }
    /** Every chosen folder with what pocket-ui may do in it: [{"uri","name","state"}], state ok / read-only / lost / gone. */
    public String copyTargets() {
        JSONArray out = new JSONArray();
        try {
            JSONArray roots = roots();
            for (int i = 0; i < roots.length(); i++) {
                String root = roots.getString(i);
                out.put(new JSONObject().put("uri", root).put("name", rootName(root)).put("state", SaveCopy.state(getContentResolver(), root)));
            }
        } catch (Exception e) { android.util.Log.w(TAG, "save copy: targets", e); }
        return out.toString();
    }
    public String copyGames(String root) { return copyStore(root).games(); }
    public String copyManifest(String root, String dir, String name) { return copyStore(root).manifest(dir, name); }
    public String copyPut(String root, String dir, String rel, String local) { return copyStore(root).put(dir, rel, local); }
    public String copyPutManifest(String root, String dir, String name, String text) { return copyStore(root).putManifest(dir, name, text); }
    public String copyRemove(String root, String dir, String rel) { return copyStore(root).remove(dir, rel); }
    public String copyGet(String root, String dir, String rel, String local) { return copyStore(root).get(dir, rel, local); }
    /** Worker-only: strictly read-only copy of one SAF battery save into a fresh local staging file. */
    public String readPickedSave(String root, String rel, String local, String maxBytes) {
        long limit;
        try { limit = Long.parseLong(maxBytes); } catch (NumberFormatException e) { limit = 64L << 20; }
        return new SaveCopy(getContentResolver(), root).readPickedSave(rel, local, limit);
    }
    /** Android's own dialogs for errors; the handheld view says them in its own pages instead (`launchOutcome`). */
    protected boolean dialogs() { return true; }
    private void error(String title, Exception e) {
        android.util.Log.e(TAG, title, e);
        if (!dialogs()) return;
        runOnUiThread(() -> new AlertDialog.Builder(this).setTitle(title).setMessage(e.getMessage()).setPositiveButton("OK", null).show());
    }
    /** Worker-only multi-root scan. Stable virtual prefixes isolate identically named disc sheets across roots. */
    public String scanLibraries(String ignored) throws Exception {
        JSONArray roots = roots(), files = new JSONArray();
        Exception failure = null;
        int scanned = 0;
        for (int i = 0; i < roots.length(); i++) {
            String root = roots.getString(i);
            try {
                JSONArray entries = new JSONArray(scanLibrary(root));
                String prefix = rootPrefix(i, root);
                for (int j = 0; j < entries.length(); j++) {
                    JSONObject entry = entries.getJSONObject(j);
                    entry.put("relative", prefix + entry.getString("relative"));
                    files.put(entry);
                }
                scanned++;
            } catch (Exception e) {
                failure = e;
                android.util.Log.w(TAG, "SAF root unavailable; other roots remain available", e);
            }
        }
        if (scanned == 0 && failure != null) throw failure;
        android.util.Log.i(TAG, "SAF multi-root scan roots=" + scanned + " entries=" + files.length());
        return files.toString();
    }
    /** Worker-only: decode a granted provider picture into a bounded private PNG. No writes to the card. */
    public String readPicture(String document) {
        android.graphics.Bitmap bitmap = null;
        try {
            Uri uri = Uri.parse(document);
            if (!"content".equals(uri.getScheme())) return "";
            byte[] bytes;
            try (InputStream in = getContentResolver().openInputStream(uri)) {
                ByteArrayOutputStream out = new ByteArrayOutputStream();
                byte[] block = new byte[16384]; int n;
                while ((n = in.read(block)) != -1) {
                    if (out.size() + n > 8388608) return "";
                    out.write(block, 0, n);
                }
                bytes = out.toByteArray();
            }
            android.graphics.BitmapFactory.Options options = new android.graphics.BitmapFactory.Options();
            options.inJustDecodeBounds = true;
            android.graphics.BitmapFactory.decodeByteArray(bytes, 0, bytes.length, options);
            if (options.outWidth <= 0 || options.outHeight <= 0 || options.outWidth > 16384 || options.outHeight > 16384) return "";
            options.inSampleSize = 1;
            while (options.outWidth / options.inSampleSize > 1024 || options.outHeight / options.inSampleSize > 1024) options.inSampleSize *= 2;
            options.inJustDecodeBounds = false;
            bitmap = android.graphics.BitmapFactory.decodeByteArray(bytes, 0, bytes.length, options);
            if (bitmap == null) return "";
            File folder = new File(getCacheDir(), "document-art");
            if (!folder.isDirectory() && !folder.mkdirs()) return "";
            // The one media worker consumes this file before its next bridge call; no growing artwork cache.
            File file = new File(folder, "current.png");
            try (OutputStream out = new FileOutputStream(file)) {
                if (!bitmap.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, out)) return "";
            }
            return file.getAbsolutePath();
        } catch (Exception e) { android.util.Log.w(TAG, "Provider picture unavailable", e); return ""; }
        finally { if (bitmap != null) bitmap.recycle(); }
    }

    private static String rootPrefix(int index, String root) throws Exception {
        if (index == 0) return "";
        byte[] digest = java.security.MessageDigest.getInstance("SHA-256").digest(root.getBytes(java.nio.charset.StandardCharsets.UTF_8));
        StringBuilder hex = new StringBuilder("@pocket-root-");
        for (int j = 0; j < 8; j++) hex.append(String.format(Locale.ROOT, "%02x", digest[j] & 255));
        return hex.toString() + "/";
    }
    /** "GameCheck" of primary:Download/GameCheck, "Phone storage" for the top of a volume. */
    private String rootName(String root) {
        try {
            Uri tree = Uri.parse(root);
            String id = DocumentsContract.getTreeDocumentId(tree);
            // Document ids can be opaque. The provider's display name is what the player selected.
            try (Cursor cursor = getContentResolver().query(DocumentsContract.buildDocumentUriUsingTree(tree, id),
                    new String[]{DocumentsContract.Document.COLUMN_DISPLAY_NAME}, null, null, null)) {
                if (cursor != null && cursor.moveToFirst() && !cursor.isNull(0) && !cursor.getString(0).isEmpty()) return cursor.getString(0);
            } catch (RuntimeException e) { android.util.Log.w(TAG, "SAF folder name unavailable", e); }
            String name = id.substring(Math.max(id.lastIndexOf('/'), id.lastIndexOf(':')) + 1);
            return name.isEmpty() ? "Phone storage" : name;
        } catch (RuntimeException e) { return "Your folder"; }
    }
    /** Worker-only, for the Game check: every chosen folder as it is now, or why it can't be read. Android's grants can vanish. */
    public String checkListing() throws Exception {
        HashSet<String> granted = new HashSet<>();
        for (android.content.UriPermission p : getContentResolver().getPersistedUriPermissions()) if (p.isReadPermission()) granted.add(p.getUri().toString());
        JSONArray roots = roots(), out = new JSONArray();
        for (int i = 0; i < roots.length(); i++) {
            String root = roots.getString(i), prefix = rootPrefix(i, root);
            JSONObject entry = new JSONObject().put("uri", root).put("name", rootName(root)).put("prefix", prefix);
            String state = "ok";
            JSONArray files = new JSONArray();
            if (!granted.contains(root)) state = "lost";
            else try {
                files = new JSONArray(scanLibrary(root));
                for (int j = 0; j < files.length(); j++) { JSONObject f = files.getJSONObject(j); f.put("relative", prefix + f.getString("relative")); }
            } catch (SecurityException e) { state = "lost"; files = new JSONArray(); }
            catch (LibraryTooBig e) { state = "big"; files = new JSONArray(); }
            catch (Exception e) { android.util.Log.w(TAG, "Game check: folder unreadable", e); state = "gone"; files = new JSONArray(); }
            out.put(entry.put("state", state).put("files", files));
        }
        return new JSONObject().put("roots", out).toString();
    }
    /** Worker-only: a document open for reading, its descriptor handed over to the caller. Empty: it can't be opened. */
    public String openDocument(String document) {
        try (android.os.ParcelFileDescriptor file = getContentResolver().openFileDescriptor(Uri.parse(document), "r")) {
            return file == null ? "" : Integer.toString(file.dup().detachFd());
        } catch (Exception e) { return ""; }
    }
    /** Settings → Plays with: the apps on the phone that take each of these profiles (comma list), as JSON. */
    public String installedApps(String profiles) { return EmulatorIntents.installedApps(this, profiles); }
    /** Stops reading a chosen folder that can't be read any more; its files aren't touched. */
    public String forgetFolder(String root) throws Exception {
        JSONArray roots = roots(), left = new JSONArray();
        for (int i = 0; i < roots.length(); i++) if (!root.equals(roots.getString(i))) left.put(roots.getString(i));
        // The same folder may hold the films or the music: then it can still be read.
        mediaFiles().release(root, strings(left));
        String tree = left.length() == 0 ? "" : left.getString(left.length() - 1);
        folderPrefs().edit().putString("trees", left.toString()).putString("tree", tree).putInt("revision", folderPrefs().getInt("revision", 0) + 1).commit();
        return "";
    }
    /** A message that stays until it is read: a title, the text and OK (an emulator app to install). */
    public String notice(String title, String text) { runOnUiThread(() -> new AlertDialog.Builder(this).setTitle(title).setMessage(text).setPositiveButton("OK", null).show()); return ""; }
    /** The drawer under the shelf (`AppDrawer`): the apps with a start icon, and starting one. */
    public String launcherApps() { return AppDrawer.list(this); }
    public String launchApp(String pkg) { return AppDrawer.launch(this, pkg); }
    /** An Android game's cover for the handheld view's shelf (`AppDrawer.cover`). */
    public String appCover(String pkg, String path) { return AppDrawer.cover(this, pkg, path); }
    public String toast(String text) { runOnUiThread(() -> android.widget.Toast.makeText(this, text, android.widget.Toast.LENGTH_LONG).show()); return ""; }
    private static final class LibraryTooBig extends IOException { LibraryTooBig(String message) { super(message); } }
    /** A sheet's names as they were written: many cue sheets are Latin-1, not UTF-8. */
    private static String sheetText(byte[] bytes) {
        try { return java.nio.charset.StandardCharsets.UTF_8.newDecoder().decode(java.nio.ByteBuffer.wrap(bytes)).toString(); }
        catch (java.nio.charset.CharacterCodingException e) { return new String(bytes, java.nio.charset.StandardCharsets.ISO_8859_1); }
    }
    /** Files and folders a listing takes; a provider answers a few thousand a second. */
    static final int MAX_ENTRIES = 50_000;
    /** Called on a Rust worker with the captured tree, never traverses providers on the UI thread. */
    public String scanLibrary(String selected) throws Exception {
        listingTrouble = "";
        JSONArray files = new JSONArray();
        if (selected.isEmpty()) return files.toString();
        Uri tree = Uri.parse(selected);
        if (!"content".equals(tree.getScheme()) || !DocumentsContract.isTreeUri(tree)) throw new IOException("Choose a ROM folder again");
        String rootName = rootName(selected);
        ArrayDeque<String[]> pending = new ArrayDeque<>();
        pending.add(new String[]{DocumentsContract.getTreeDocumentId(tree), "", "0"});
        HashSet<String> visited = new HashSet<>();
        int seen = 0, metadataBytes = 0;
        while (!pending.isEmpty()) {
            String[] folder = pending.removeFirst();
            if (!visited.add(folder[0])) continue;
            int depth = Integer.parseInt(folder[2]);
            Uri children = DocumentsContract.buildChildDocumentsUriUsingTree(tree, folder[0]);
            String[] projection = {DocumentsContract.Document.COLUMN_DOCUMENT_ID, DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                DocumentsContract.Document.COLUMN_MIME_TYPE, DocumentsContract.Document.COLUMN_SIZE, DocumentsContract.Document.COLUMN_LAST_MODIFIED};
            try (Cursor cursor = getContentResolver().query(children, projection, null, null, null)) {
                if (cursor == null) throw new IOException("Provider did not return the folder");
                while (cursor.moveToNext()) {
                    if (++seen > MAX_ENTRIES) {
                        listingTrouble = "big";
                        throw new LibraryTooBig("Library exceeds 50,000 entries; choose a smaller folder");
                    }
                    String id = cursor.getString(0), name = cursor.getString(1), mime = cursor.getString(2);
                    if (name == null || name.equals(".") || name.equals("..") || name.contains("/") || name.contains("\\")) continue;
                    String relative = folder[1] + name;
                    if (DocumentsContract.Document.MIME_TYPE_DIR.equals(mime)) {
                        if (name.equals(SaveCopy.FOLDER)) continue; // the saves' copies: no game in there
                        if (depth >= 32) throw new IOException("Library exceeds 32 folder levels");
                        pending.add(new String[]{id, relative + "/", Integer.toString(depth + 1)});
                    } else {
                        JSONObject entry = new JSONObject();
                        entry.put("uri", DocumentsContract.buildDocumentUriUsingTree(tree, id).toString());
                        entry.put("relative", relative);
                        entry.put("root_name", rootName);
                        entry.put("id", id);
                        entry.put("authority", tree.getAuthority());
                        boolean optionalText = name.equalsIgnoreCase("gamelist.xml") || name.toLowerCase(Locale.ROOT).endsWith(".cht");
                        if ((optionalText && metadataBytes < 8388608) || name.toLowerCase(Locale.ROOT).matches(".*\\.(m3u|cue|gdi)$")) {
                            Uri document = DocumentsContract.buildDocumentUriUsingTree(tree, id);
                            try (InputStream in = getContentResolver().openInputStream(document)) {
                                ByteArrayOutputStream out = new ByteArrayOutputStream();
                                byte[] bytes = new byte[4096]; int n;
                                while (out.size() <= 262144 && (n = in.read(bytes)) != -1) out.write(bytes, 0, n);
                                if (out.size() > 262144) {
                                    if (!optionalText) throw new IOException("Disc sheet too large: " + relative);
                                } else { entry.put("sheet", sheetText(out.toByteArray())); if (optionalText) metadataBytes += out.size(); }
                            } catch (IOException | SecurityException e) {
                                if (!optionalText) throw e;
                                android.util.Log.w(TAG, "Optional game metadata unavailable", e);
                            }
                        }
                        entry.put("size", cursor.isNull(3) ? -1 : cursor.getLong(3));
                        entry.put("modified", cursor.isNull(4) ? 0 : cursor.getLong(4));
                        files.put(entry);
                    }
                }
            }
        }
        android.util.Log.i(TAG, "SAF scan entries=" + files.length());
        return files.toString();
    }
    public String volumeState() {
        AudioManager audio = (AudioManager)getSystemService(Context.AUDIO_SERVICE);
        int max = audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC);
        int value = audio.getStreamVolume(AudioManager.STREAM_MUSIC);
        return (max == 0 ? 0 : value * 100 / max) + "," + (audio.isStreamMute(AudioManager.STREAM_MUSIC) || !audioFocus);
    }
    /** The media volume as the handheld view's row has it (`android_controls.rs`): "index,max,muted", the device's own steps. */
    public String volumeLevels() {
        AudioManager audio = (AudioManager)getSystemService(Context.AUDIO_SERVICE);
        return audio.getStreamVolume(AudioManager.STREAM_MUSIC) + "," + audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC) + "," + audio.isStreamMute(AudioManager.STREAM_MUSIC);
    }
    /** Sets the media volume to a step (no permission, no system panel: the row has its own bar). */
    public String setVolumeIndex(String index) {
        AudioManager audio = (AudioManager)getSystemService(Context.AUDIO_SERVICE);
        try {
            int max = audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC);
            int to = Math.max(0, Math.min(max, Integer.parseInt(index.trim())));
            audio.setStreamVolume(AudioManager.STREAM_MUSIC, to, 0);
            android.util.Log.i(TAG, "handheld volume: step " + to + " of " + max);
            return "";
        } catch (RuntimeException e) { return "Volume not changed: " + e.getMessage(); }
    }
    /** Whether the view sets this window's brightness (the handheld view's Quick settings row does, `HandheldActivity`). */
    protected boolean ownsBrightness() { return false; }
    private static final int MIN_BRIGHTNESS = 5;
    private int storedBrightness() { return getSharedPreferences("handheld", MODE_PRIVATE).getInt("brightness", -1); }
    /** START/HOME + Vol in a game from this view changed the brightness (PlayerActivity.setBrightness, another process): it is
     *  the shelf's now too, as on Linux, where the brightness is the device's. Read once when this view is back, then gone. */
    private void adoptGameBrightness() {
        java.io.File file = new java.io.File(getFilesDir(), PlayerActivity.GAME_BRIGHTNESS);
        if (!file.exists()) return;
        int value;
        try {
            value = Integer.parseInt(new String(java.nio.file.Files.readAllBytes(file.toPath()), java.nio.charset.StandardCharsets.US_ASCII).trim());
        } catch (java.io.IOException e) { android.util.Log.w(TAG, "game brightness: " + e.getMessage()); return; }
        catch (RuntimeException e) { value = -1; }
        // Kept before the file goes (commit, not apply): a level read is never lost; rubbish is dropped.
        if (value >= MIN_BRIGHTNESS && value <= 100 && !getSharedPreferences("handheld", MODE_PRIVATE).edit().putInt("brightness", value).commit()) return;
        if (!file.delete()) android.util.Log.w(TAG, "game brightness: file stays");
    }
    private void applyBrightness(int percent) {
        android.view.WindowManager.LayoutParams attrs = getWindow().getAttributes();
        attrs.screenBrightness = percent < 0 ? android.view.WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE : Math.max(MIN_BRIGHTNESS, Math.min(100, percent)) / 100f;
        getWindow().setAttributes(attrs);
    }
    /** The window's brightness in percent: this window's own level once the row set one, else Android's (readable without a permission); "" when neither is known. */
    public String brightnessState() {
        float own = getWindow().getAttributes().screenBrightness;
        if (own >= 0) return Integer.toString(Math.round(own * 100));
        int stored = ownsBrightness() ? storedBrightness() : -1;
        if (stored >= 0) return Integer.toString(stored);
        try { return Integer.toString(android.provider.Settings.System.getInt(getContentResolver(), android.provider.Settings.System.SCREEN_BRIGHTNESS) * 100 / 255); }
        catch (Exception e) { return ""; }
    }
    /** This window, now, and kept for the next start and for the player the shelf starts (launchPath). Android's own brightness stays as it is. */
    public String setBrightness(String percent) {
        int value;
        try { value = Math.max(MIN_BRIGHTNESS, Math.min(100, Integer.parseInt(percent.trim()))); } catch (RuntimeException e) { return "Brightness not changed"; }
        getSharedPreferences("handheld", MODE_PRIVATE).edit().putInt("brightness", value).apply();
        runOnUiThread(() -> applyBrightness(value));
        android.util.Log.i(TAG, "handheld brightness: window " + value + " %");
        return "";
    }
    @SuppressWarnings("deprecation") public String speakerState() {
        AudioManager audio = (AudioManager)getSystemService(Context.AUDIO_SERVICE);
        return Boolean.toString(!audio.isBluetoothA2dpOn());
    }
    public String localAudioOutput(String device) { return AudioRoute.localOutput(this, device); }
    /** RetroAchievements (`achievements::http::AndroidHttp`): one HTTPS request, one answer; worker threads only. */
    public String raRequest(String address, String post, String contentType, String userAgent) { return RaHttp.request(address, post, contentType, userAgent); }
    public String raDownload(String address, String destination, String userAgent) { return RaHttp.download(address, destination, userAgent); }
    /** RomM over HTTPS (`romm_net::AndroidNet`): one request, one answer; one file appended from its length. Worker threads only. */
    public String rommRequest(String method, String address, String token, String json, String userAgent) { return RommHttp.request(method, address, token, json, userAgent); }
    /** "on"/"off" around a RomM game's download, https and plain http alike (`romm_net::AndroidNet::fetch`): the screen stays on (`Awake`). */
    public String awakeHold(String on) { if ("on".equals(on)) Awake.begin(); else Awake.end(); return ""; }
    public String rommFetch(String address, String token, String destination, String stopFile, String size, String userAgent) { return RommHttp.fetch(address, token, destination, stopFile, size, userAgent); }
    /** One save to RomM over HTTPS (`romm_net::AndroidNet::upload`, `romm_saves`): a multipart POST. Worker threads only. */
    public String rommUpload(String address, String token, String path, String field, String fileName, String userAgent) { return RommHttp.upload(address, token, path, field, fileName, userAgent); }
    /** One RomM 5.5+ snapshot push over HTTPS (`romm_net::AndroidNet::upload_with_fields`, `romm_saves`): text fields plus a file part. Worker threads only. */
    public String rommUploadFields(String address, String token, String fields, String path, String field, String fileName, String userAgent) { return RommHttp.uploadFields(address, token, fields, path, field, fileName, userAgent); }
    /** Android's TLS trust store; redirects remain HTTPS; bounded responses and worker-only disk writes. */
    public String httpGet(String address, String destination, String maximum) throws Exception {
        long limit = Long.parseLong(maximum);
        if (limit <= 0 || limit > 32 * 1024 * 1024) throw new IOException("Invalid download limit");
        URL url = new URL(address);
        for (int hop = 0; hop < 6; hop++) {
            if (!"https".equals(url.getProtocol())) throw new IOException("HTTPS required");
            HttpURLConnection connection = (HttpURLConnection)url.openConnection();
            connection.setConnectTimeout(10000); connection.setReadTimeout(15000); connection.setInstanceFollowRedirects(false);
            connection.setRequestProperty("User-Agent", "pocket-ui-android/0.1");
            try {
                int status = connection.getResponseCode();
                if (status >= 300 && status < 400) {
                    String location = connection.getHeaderField("Location");
                    if (location == null) throw new IOException("Redirect without a destination");
                    url = new URL(url, location); continue;
                }
                if (status != 200) throw new IOException("HTTP " + status);
                if (connection.getContentLengthLong() > limit) throw new IOException("Download too large");
                ByteArrayOutputStream text = destination.isEmpty() ? new ByteArrayOutputStream() : null;
                try (InputStream in = connection.getInputStream(); OutputStream out = text != null ? text : new FileOutputStream(destination)) {
                    byte[] buffer = new byte[16384]; long total = 0; long deadline = android.os.SystemClock.elapsedRealtime() + 60000;
                    int n;
                    while ((n = in.read(buffer)) != -1) {
                        if ((total += n) > limit || android.os.SystemClock.elapsedRealtime() > deadline) throw new IOException("Download limit reached");
                        out.write(buffer, 0, n);
                    }
                }
                return "OK\n" + (text == null ? "" : text.toString("UTF-8"));
            } finally { connection.disconnect(); }
        }
        throw new IOException("Too many redirects");
    }
    /** The handheld view's file downloads (`update::download` → `platform::http::download_file`, the starter pack): Android has no
     *  curl. Continues a partial file, HTTPS only, exactly `size` bytes; the file `stop` appearing cancels it. Worker threads only. */
    public String httpDownload(String address, String destination, String size, String stop) throws Exception {
        File halt = new File(stop);
        ResumableDownload.fetch(address, new File(destination), Long.parseLong(size), url -> {
            HttpURLConnection connection = (HttpURLConnection)url.openConnection();
            connection.setRequestProperty("User-Agent", "pocket-ui-android/0.1");
            return connection;
        }, new ResumableDownload.Hooks() {
            public void check() throws IOException { if (halt.exists()) throw new IOException("Download cancelled"); }
            public void progress(long bytes) {}
        });
        return "OK";
    }
    /** A game's Activity (our player or another app), when the start's scene lets it. The handheld view first hands its
     *  second display over (`SecondDisplay.handOff`) and says which way the start `attempt` went. */
    protected void startGame(long attempt,Intent intent){startActivity(intent);}
    /**
     * The start of a game under way, by the number the native loop gave it before it asked (`launch_attempt.rs`; the
     * numbers only go up). One start at a time: every answer names its start, and one about an earlier start changes
     * nothing. A start ends once, handed to Android, failed (with its reason) or cancelled, and `outcome` says which until
     * the next start. Its lock is held for these fields only, never over a file, a provider or Android: the native loop takes
     * it while Android's UI thread waits for the view to go behind. No Android types (scripts/android/test/LaunchAttemptsTest.java).
     */
    static final class LaunchAttempts {
        private enum Phase { NONE, PREPARING, HANDING, HANDED, FAILED, CANCELLED }
        private long attempt;
        private Phase phase=Phase.NONE;
        private String why="";
        private boolean holding;
        private Runnable held;
        private void turnTo(long next){attempt=next;phase=Phase.NONE;why="";holding=false;held=null;}
        /** The start's scene plays: what is ready waits for `release`. False: a start is being handed to Android, or a later one is here. */
        synchronized boolean hold(long next){
            if(next<=attempt||phase==Phase.HANDING)return false;
            turnTo(next);holding=true;return true;
        }
        /** The start `next` is on its way. An earlier one still being made ready gives way to it. False as for `hold`. */
        synchronized boolean begin(long next){
            if(next!=attempt||phase!=Phase.NONE){
                if(next<=attempt||phase==Phase.HANDING)return false;
                turnTo(next);
            }
            phase=Phase.PREPARING;return true;
        }
        /** Still wanted and not handed over yet: whoever makes `of` ready goes on only then. */
        synchronized boolean waiting(long of){return of==attempt&&phase==Phase.PREPARING;}
        /** A start is held or being made ready. */
        synchronized boolean underway(){return holding||phase==Phase.PREPARING||phase==Phase.HANDING;}
        /** `of` is ready: true when `go` may run now; else the scene's end runs it, or nobody (cancelled). */
        synchronized boolean ready(long of,Runnable go){
            if(!waiting(of))return false;
            if(holding){held=go;return false;}
            return true;
        }
        /** The scene of `of` is over: what waited for it, or null. */
        synchronized Runnable release(long of){
            if(of!=attempt)return null;
            Runnable go=held;holding=false;held=null;return go;
        }
        /** Right before `startActivity`, on the UI thread: from here on a cancel comes too late and the result counts.
         *  `wanted`: the native loop's own word (`nativeLaunchWanted`); it may have closed the start and not reached us. */
        synchronized boolean claim(long of,java.util.function.BooleanSupplier wanted){
            if(!waiting(of))return false;
            if(!wanted.getAsBoolean()){cancel(of);return false;}
            phase=Phase.HANDING;return true;
        }
        synchronized void handed(long of){if(of==attempt&&phase==Phase.HANDING)phase=Phase.HANDED;}
        /** False: `of` is over already (cancelled, or a later start is here), nobody wants the reason. */
        synchronized boolean failed(long of,String reason){
            if(of!=attempt||(phase!=Phase.PREPARING&&phase!=Phase.HANDING))return false;
            phase=Phase.FAILED;why=reason;holding=false;held=null;return true;
        }
        /** "stopped": nothing of `of` comes up any more, also when Java hadn't heard of it yet. Else how far it got. */
        synchronized String cancel(long of){
            if(of<attempt)return "stopped";
            // `of` was refused for the one Android is being given: that one keeps its place.
            if(of>attempt&&phase==Phase.HANDING)return "stopped";
            if(of==attempt&&(phase==Phase.HANDING||phase==Phase.HANDED||phase==Phase.FAILED))return outcome(of);
            turnTo(of);phase=Phase.CANCELLED;return "stopped";
        }
        /** "preparing", "handing", "handed", "cancelled", "unknown", or "failed" and the reason from the second line on. */
        synchronized String outcome(long of){
            if(of!=attempt||phase==Phase.NONE)return "unknown";
            if(phase==Phase.FAILED)return "failed\n"+why;
            return phase.name().toLowerCase(java.util.Locale.ROOT);
        }
    }
    /** Of the process, as the native loop is: it outlives an Activity Android makes anew. */
    private static final LaunchAttempts LAUNCHES=new LaunchAttempts();
    private static final String BUSY="Already opening a game";
    /** The launcher's start animation (`insert.rs`): the game is made ready at once and comes when the animation lets it. "" or why not. */
    public String holdLaunch(String attempt){
        if(!LAUNCHES.hold(Long.parseLong(attempt)))return BUSY;
        // The player's process comes up while the animation plays: shorter on black afterwards, and Android shows no splash for a running process.
        try{startService(new Intent(this,PlayerWarm.class));}catch(RuntimeException e){android.util.Log.w(TAG,"player warm-up",e);}
        return "";
    }
    public String releaseLaunch(String attempt){Runnable go=LAUNCHES.release(Long.parseLong(attempt));if(go!=null)go.run();return "";}
    /** Left the launcher before the game came, or it wasn't ready in time: nothing comes up later (`LaunchAttempts.cancel`). */
    public String cancelLaunch(String attempt){return LAUNCHES.cancel(Long.parseLong(attempt));}
    /** How the start stands (`LaunchAttempts.outcome`). */
    public String launchOutcome(String attempt){return LAUNCHES.outcome(Long.parseLong(attempt));}
    /** A start is held by its scene or being made ready. */
    protected static boolean launchUnderway(){return LAUNCHES.underway();}
    /** Whether this window has the focus now (`app_android::android_app_handed`). */
    public String windowFocused(){return Boolean.toString(hasWindowFocus());}
    /** The native loop still wants the start `attempt` (`launch_attempt.rs`, `Attempts::wanted`); `taking`: Android is given it
     *  now, a yes means its result counts and comes with `nativeLaunchTaken`. Never waits. */
    protected abstract boolean nativeLaunchWanted(long attempt,boolean taking);
    protected abstract void nativeLaunchTaken(long attempt,boolean handed,String why);
    /** Still being made ready, here and for the native loop: a start it closed is over also when its cancel didn't get here. */
    private boolean launchCurrent(long attempt){
        if(!LAUNCHES.waiting(attempt))return false;
        if(nativeLaunchWanted(attempt,false))return true;
        LAUNCHES.cancel(attempt); // Nothing to a start Android was given meanwhile.
        return false;
    }
    private static void whenReleased(long attempt,Runnable go){if(LAUNCHES.ready(attempt,go))go.run();}
    /** One step of a start that may take its time (Android's package list, a slow card), off the UI thread and off the native
     *  loop. What it throws ends the start with that reason. */
    private interface Step{void run() throws Exception;}
    private void launchStep(String name,long attempt,Step step){
        new Thread(()->{try{if(launchCurrent(attempt))step.run();}catch(Exception e){launchError(attempt,"Emulator couldn't start",e);}},name).start();
    }
    /** The UI thread's part of a start: the look whether it is still wanted, and Android. True: Android has it. `word`: the
     *  reason when Android refuses, null for Android's own. */
    private boolean handOver(long attempt,Intent intent,String word){
        if(!LAUNCHES.claim(attempt,()->nativeLaunchWanted(attempt,true))){android.util.Log.i(TAG,"launch: cancelled start dropped");return false;}
        try{startGame(attempt,intent);LAUNCHES.handed(attempt);nativeLaunchTaken(attempt,true,"");return true;}
        catch(RuntimeException e){
            String why=word==null?"Game couldn't start: "+(e.getMessage()==null?e.toString():e.getMessage()):word;
            launchError(attempt,"Game couldn't start",new IOException(why,e));
            nativeLaunchTaken(attempt,false,why);
            return false;
        }
    }
    /** The start `attempt` ended without a game, and why. */
    private void launchError(long attempt,String title,Exception e){
        if(LAUNCHES.failed(attempt,e.getMessage()==null?e.toString():e.getMessage()))error(title,e);
        else android.util.Log.i(TAG,"launch: cancelled start ended: "+e);
    }
    /** Settings → View from before 0.9.x: the app has one view now (HandheldActivity, this one). The choice is kept as
     *  handheld and nothing opens; "Unknown view" for anything else. */
    public String setView(String view) {
        if (!view.equals(Views.HANDHELD) && !view.equals(Views.MOBILE)) return "Unknown view";
        Views.save(this, Views.HANDHELD);
        return "";
    }
    /** The handheld view reads the games where they are: "true" once Android lets it (All files access, or storage read
     *  before Android 11). */
    public String filesAccess() {
        if (android.os.Build.VERSION.SDK_INT >= 30) return Boolean.toString(android.os.Environment.isExternalStorageManager());
        // Writing, not only reading: the save mirror writes into shared storage (both are one question to the player).
        return Boolean.toString(checkSelfPermission(android.Manifest.permission.WRITE_EXTERNAL_STORAGE) == android.content.pm.PackageManager.PERMISSION_GRANTED);
    }
    /** The roots of the memory cards and drives Android has mounted, one path per line (src/android_volumes.rs): many devices
     *  don't let an app list /storage, or mount a card under a name of their own, but Android's StorageManager knows it. */
    public String removableVolumes() {
        List<String> directories = new ArrayList<>(), uuids = new ArrayList<>(), filesDirs = new ArrayList<>();
        try {
            android.os.storage.StorageManager storage = getSystemService(android.os.storage.StorageManager.class);
            if (storage != null) for (android.os.storage.StorageVolume volume : storage.getStorageVolumes()) {
                if (!volume.isRemovable() || !android.os.Environment.MEDIA_MOUNTED.equals(volume.getState())) continue;
                File directory = android.os.Build.VERSION.SDK_INT >= 30 ? volume.getDirectory() : null;
                directories.add(directory == null ? null : directory.getPath());
                uuids.add(volume.getUuid());
            }
        } catch (RuntimeException e) { android.util.Log.w(TAG, "storage volumes", e); }
        try {
            for (File dir : getExternalFilesDirs(null)) {
                // Null for a volume that went away meanwhile.
                if (dir != null && android.os.Environment.isExternalStorageRemovable(dir) && android.os.Environment.MEDIA_MOUNTED.equals(android.os.Environment.getExternalStorageState(dir)))
                    filesDirs.add(dir.getPath());
            }
        } catch (RuntimeException e) { android.util.Log.w(TAG, "app folders on cards", e); }
        return String.join("\n", FileAccess.removableRoots(directories, uuids, filesDirs, getPackageName()));
    }
    /** The handheld view's start (android/handheld): a game by its real path (the view has All files access), in our own
     *  player, without a copy; it comes when the start's scene lets it (`holdLaunch`/`releaseLaunch`). "" or why not. */
    public String launchPath(String attempt,String path,String core,String key,String title,String system,String settings,String bios){
        if(!core.matches("[a-z][a-z0-9_]{0,39}")||corePath(core).isEmpty())return "System not downloaded: "+core;
        if(!key.matches("[a-f0-9]{16}"))return "Invalid game identity";
        if(!new File(path).canRead())return "Can't read "+path;
        // The BIOS files in the ROMs folders' bios, into the player's own folder (as launchInternal does with the chosen folders').
        try{copyBios(new JSONArray(bios));}catch(org.json.JSONException e){android.util.Log.w(TAG,"bios list",e);}
        if(core.equals("yabasanshiro")&&!BiosFiles.hasSaturn(new File(getFilesDir(),"bios")))
            return inLanguage(settings,"Saturn needs a BIOS. Put saturn_bios.bin, sega_101.bin or mpr-17933.bin in ROMs/bios.","Saturn braucht ein BIOS. Lege saturn_bios.bin, sega_101.bin oder mpr-17933.bin in ROMs/bios.","Saturn necesita una BIOS. Añade saturn_bios.bin, sega_101.bin o mpr-17933.bin a ROMs/bios.","O Saturn precisa de uma BIOS. Coloque saturn_bios.bin, sega_101.bin ou mpr-17933.bin em ROMs/bios.","Saturn a besoin d'un BIOS. Mets saturn_bios.bin, sega_101.bin ou mpr-17933.bin dans ROMs/bios.","Saturn richiede un BIOS. Metti saturn_bios.bin, sega_101.bin o mpr-17933.bin in ROMs/bios.");
        if(system.equals("pcenginecd")&&!BiosFiles.hasPcEngineCd(new File(getFilesDir(),"bios")))
            return inLanguage(settings,"PC Engine CD needs a BIOS. Put syscard3.pce in ROMs/bios.","PC Engine CD braucht ein BIOS. Lege syscard3.pce in ROMs/bios.","PC Engine CD necesita una BIOS. Añade syscard3.pce a ROMs/bios.","O PC Engine CD precisa de uma BIOS. Coloque syscard3.pce em ROMs/bios.","PC Engine CD a besoin d'un BIOS. Mets syscard3.pce dans ROMs/bios.","PC Engine CD richiede un BIOS. Metti syscard3.pce in ROMs/bios.");
        if(system.equals("fds")&&!BiosFiles.hasFds(new File(getFilesDir(),"bios")))
            return inLanguage(settings,"Famicom Disk System needs a BIOS. Put disksys.rom in ROMs/bios.","Famicom Disk System braucht ein BIOS. Lege disksys.rom in ROMs/bios.","Famicom Disk System necesita una BIOS. Añade disksys.rom a ROMs/bios.","O Famicom Disk System precisa de uma BIOS. Coloque disksys.rom em ROMs/bios.","Famicom Disk System a besoin d'un BIOS. Mets disksys.rom dans ROMs/bios.","Famicom Disk System richiede un BIOS. Metti disksys.rom in ROMs/bios.");
        if(system.equals("segacd")&&!BiosFiles.hasSegaCd(new File(getFilesDir(),"bios")))
            return inLanguage(settings,"Sega CD needs a BIOS. Put bios_CD_U.bin, bios_CD_E.bin or bios_CD_J.bin in ROMs/bios.","Sega CD braucht ein BIOS. Lege bios_CD_U.bin, bios_CD_E.bin oder bios_CD_J.bin in ROMs/bios.","Sega CD necesita una BIOS. Añade bios_CD_U.bin, bios_CD_E.bin o bios_CD_J.bin a ROMs/bios.","O Sega CD precisa de uma BIOS. Coloque bios_CD_U.bin, bios_CD_E.bin ou bios_CD_J.bin em ROMs/bios.","Sega CD a besoin d'un BIOS. Mets bios_CD_U.bin, bios_CD_E.bin ou bios_CD_J.bin dans ROMs/bios.","Sega CD richiede un BIOS. Metti bios_CD_U.bin, bios_CD_E.bin o bios_CD_J.bin in ROMs/bios.");
        final long id=Long.parseLong(attempt);
        if(!LAUNCHES.begin(id))return BUSY;
        Intent player=new Intent(this,PlayerActivity.class).putExtra("core",corePath(core)).putExtra("rom",path).putExtra("system",system).putExtra("key",key).putExtra("title",title).putExtra("settings",settings).addFlags(Intent.FLAG_ACTIVITY_NO_ANIMATION);
        if(ownsBrightness()&&storedBrightness()>=0)player.putExtra("brightness",storedBrightness()); // the level chosen on the shelf holds in the game
        whenReleased(id,()->runOnUiThread(()->handOver(id,player,null)));
        return "";
    }
    /** The handheld view's start in another emulator app (`EmulatorIntents.createForPath`): the game by its real path, when the
     *  start's scene lets it (`holdLaunch`/`releaseLaunch`). "" once it is on its way; how it ends is `launchOutcome`'s, a
     *  failure as a word or sentence for `android_handheld::app_start_failed`. Nothing here waits: not the native loop
     *  that asks, and not the UI thread, which only gets the finished start. */
    public String launchApp(String attempt,String path,String pkg,String profile){
        final long id=Long.parseLong(attempt);
        if(!LAUNCHES.begin(id))return BUSY;
        launchStep("pocket-launch",id,()->{
            java.io.File file=new java.io.File(path);
            if(!file.canRead())throw new IOException("Can't read "+path);
            final Intent intent=EmulatorIntents.createForPath(this,file,profile,pkg);
            // The game still running there (after "Back to the shelf") comes to the front instead of a new start over it (RunningGame).
            final String app=intent.getComponent()==null?"":intent.getComponent().getPackageName(),path0=file.getAbsolutePath();
            final File last=new File(getFilesDir(),"last-app-game-"+app); // per app: a game in another app between them keeps it
            final String boot=Integer.toString(android.provider.Settings.Global.getInt(getContentResolver(),android.provider.Settings.Global.BOOT_COUNT,-1));
            final String before=readSmall(last),game=RunningGame.after(before,app,path0,boot);
            intent.setFlags(RunningGame.flags(intent.getFlags(),before,app,path0,boot));
            if(EmulatorIntents.isRetroArch(app)&&!EmulatorIntents.readsSharedFiles(this,app))throw new IOException("files");
            String noPath=EmulatorIntents.pathAppWouldGetUri(this,app,file);
            if(noPath!=null)throw new IOException(noPath);
            // The playing note (with a new launch id) after the scene and before the start: a pause-menu press for the game
            // before is stale from here on. It is synced to the storage, so it has a thread too.
            whenReleased(id,()->launchStep("pocket-launch-note",id,()->{
                if(!notePlaying(id,app))throw new IOException("storage");
                runOnUiThread(()->{
                    boolean handed=handOver(id,intent,"open");
                    new Thread(()->{if(handed)writeSmall(last,game);else dropPlaying(id);},"pocket-launch-end").start();
                });
            }));
        });
        return "";
    }
    /** The start whose playing note is in force (`Extras.gameStarted`), 0 for none. Its own lock: a write that hangs keeps
     *  only the next note waiting, and a note written too late never replaces a later start's. */
    private static final Object PLAYING_NOTE=new Object();
    private static long playingNote;
    private boolean notePlaying(long attempt,String app){
        synchronized(PLAYING_NOTE){
            if(!launchCurrent(attempt))return true;
            playingNote=attempt;
            boolean kept=Extras.gameStarted(this,app.isEmpty()?null:app);
            if(!kept||!launchCurrent(attempt))dropPlaying(attempt);
            return kept;
        }
    }
    /** The start `attempt` didn't become a game: its note goes, a later start's stays. */
    private void dropPlaying(long attempt){
        synchronized(PLAYING_NOTE){if(playingNote==attempt){playingNote=0;Extras.gameEnded(this);}}
    }
    /** The handheld view's start's scene for an Android game (Ports & apps): held as `holdLaunch`, without our player's
     *  warm-up (no game of ours comes). */
    public String holdAppLaunch(String attempt){return LAUNCHES.hold(Long.parseLong(attempt))?"":BUSY;}
    /** The handheld view's start of an Android game (Ports & apps, `android_games`): the app as a home screen starts it
     *  (`AppDrawer.launch`), when the start's scene lets it (`holdAppLaunch`/`releaseLaunch`). "" once it is on its way; how it
     *  ends is `launchOutcome`'s ("missing": the app went, "open": Android refused it). */
    public String launchGameApp(String attempt,String pkg){
        final long id=Long.parseLong(attempt);
        if(!LAUNCHES.begin(id))return BUSY;
        // Opened only while this window has the focus: Home pressed after the scene let go would else open the game over
        // the home screen before the handheld view hears of it. Without the focus (the shade pulled down)
        // it waits; Home's cancel (`cancelLaunch`) drops it; after 25 s it gives up (inside the handheld view's 30 s watch).
        final long until=android.os.SystemClock.uptimeMillis()+25000;
        launchStep("pocket-launch",id,()->{
            final Intent intent=getPackageManager().getLaunchIntentForPackage(pkg);
            if(intent==null)throw new IOException("missing");
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK|Intent.FLAG_ACTIVITY_RESET_TASK_IF_NEEDED);
            final android.os.Handler main=new android.os.Handler(android.os.Looper.getMainLooper());
            whenReleased(id,()->main.post(new Runnable(){public void run(){
                if(!launchCurrent(id))return;
                if(hasWindowFocus()){handOver(id,intent,"open");return;}
                if(android.os.SystemClock.uptimeMillis()<until)main.postDelayed(this,100);
                else launchError(id,"Game couldn't start",new IOException("open"));
            }}));
        });
        return "";
    }
    /** A small note file, "" when it is missing or unreadable. */
    private static String readSmall(File f){
        try{return new String(java.nio.file.Files.readAllBytes(f.toPath()),java.nio.charset.StandardCharsets.UTF_8);}catch(IOException|RuntimeException e){return "";}
    }
    /** Best effort: without the note the next start of the same game is a new start, as before. */
    private static void writeSmall(File f,String text){
        try(java.io.FileOutputStream out=new java.io.FileOutputStream(f)){out.write(text.getBytes(java.nio.charset.StandardCharsets.UTF_8));}
        catch(IOException|RuntimeException e){android.util.Log.w(TAG,"launchApp: last game not kept: "+e);}
    }
    /**
     * Check direct access or stage a game on a worker, then enter our own EGL player. URI identity owns its saves. `parts`: a disc sheet's files as
     * `[{"uri","name"}]` (`document_library::Part`), copied beside it; `bios`: the supported BIOS files among the chosen
     * folders, the same way, for the player's private BIOS folder. Both "[]" for a cartridge.
     */
    protected abstract String nativePrepareDocument(int fd,String key,String name);
    /** Large-file CRC work stays on the content worker while the insertion animation runs. */
    private void prepareDirectDocument(String document,String key,String name) throws IOException {
        try(android.os.ParcelFileDescriptor fd=getContentResolver().openFileDescriptor(Uri.parse(document),"r")){
            if(fd==null)throw new FileNotFoundException("no descriptor");
            if(fd.getStatSize()>(64L<<20)){
                String error=nativePrepareDocument(fd.dup().detachFd(),key,name);
                if(!error.isEmpty())throw new IOException(error);
            }
        }
    }
    public String launchInternal(String attempt,String document,String relative,String core,String key,String title,String system,String settings,String parts,String bios) {
        final long id=Long.parseLong(attempt);
        if(!LAUNCHES.begin(id))return BUSY;
        new Thread(()->{
            try {
                if (!core.matches("[a-z][a-z0-9_]{0,39}") || corePath(core).isEmpty())
                    throw new IOException("System not downloaded: " + core);
                if (!key.matches("[a-f0-9]{16}")) throw new IOException("Invalid game identity");
                String name=relative.substring(relative.lastIndexOf('/')+1);
                if(name.isEmpty()||name.equals(".")||name.equals("..")||name.contains("\\"))throw new IOException("Invalid ROM name");
                List<GameCopy.Part> set=new ArrayList<>();
                JSONArray listed=new JSONArray(parts);
                for(int i=0;i<listed.length();i++)set.add(new GameCopy.Part(Uri.parse(listed.getJSONObject(i).getString("uri")),listed.getJSONObject(i).getString("name")));
                CopyWindow window=new CopyWindow(title,settings,id);
                File rom;
                String copyReason=GameDirect.probe(this,Uri.parse(document),core,name,!set.isEmpty());
                final boolean direct=copyReason==null;
                android.util.Log.i(TAG,"content: "+(direct?"direct descriptor":"copy: "+copyReason));
                try{
                    copyBios(new JSONArray(bios));
                    if(core.equals("yabasanshiro")&&!BiosFiles.hasSaturn(new File(getFilesDir(),"bios")))
                        throw new IOException(inLanguage(settings,"Saturn needs a BIOS. Put saturn_bios.bin, sega_101.bin or mpr-17933.bin in a selected folder, then run Game check.","Saturn braucht ein BIOS. Lege saturn_bios.bin, sega_101.bin oder mpr-17933.bin in einen gewählten Ordner und starte Spiele prüfen.","Saturn necesita una BIOS. Añade saturn_bios.bin, sega_101.bin o mpr-17933.bin a una carpeta seleccionada y ejecuta Revisar juegos.","O Saturn precisa de uma BIOS. Coloque saturn_bios.bin, sega_101.bin ou mpr-17933.bin em uma pasta escolhida e execute Verificação de jogos.","Saturn a besoin d'un BIOS. Mets saturn_bios.bin, sega_101.bin ou mpr-17933.bin dans un dossier choisi, puis lance la vérification des jeux.","Saturn richiede un BIOS. Metti saturn_bios.bin, sega_101.bin o mpr-17933.bin in una cartella scelta, poi avvia Controllo giochi."));
                    if(system.equals("pcenginecd")&&!BiosFiles.hasPcEngineCd(new File(getFilesDir(),"bios")))
                        throw new IOException(inLanguage(settings,"PC Engine CD needs a BIOS. Put syscard3.pce in a selected folder, then run Game check.","PC Engine CD braucht ein BIOS. Lege syscard3.pce in einen gewählten Ordner und starte Spiele prüfen.","PC Engine CD necesita una BIOS. Añade syscard3.pce a una carpeta seleccionada y ejecuta Revisar juegos.","O PC Engine CD precisa de uma BIOS. Coloque syscard3.pce em uma pasta escolhida e execute Verificação de jogos.","PC Engine CD a besoin d'un BIOS. Mets syscard3.pce dans un dossier choisi, puis lance la vérification des jeux.","PC Engine CD richiede un BIOS. Metti syscard3.pce in una cartella scelta, poi avvia Controllo giochi."));
                    if(system.equals("fds")&&!BiosFiles.hasFds(new File(getFilesDir(),"bios")))
                        throw new IOException(inLanguage(settings,"Famicom Disk System needs a BIOS. Put disksys.rom in a selected folder, then run Game check.","Famicom Disk System braucht ein BIOS. Lege disksys.rom in einen gewählten Ordner und starte Spiele prüfen.","Famicom Disk System necesita una BIOS. Añade disksys.rom a una carpeta seleccionada y ejecuta Revisar juegos.","O Famicom Disk System precisa de uma BIOS. Coloque disksys.rom em uma pasta escolhida e execute Verificação de jogos.","Famicom Disk System a besoin d'un BIOS. Mets disksys.rom dans un dossier choisi, puis lance la vérification des jeux.","Famicom Disk System richiede un BIOS. Metti disksys.rom in una cartella scelta, poi avvia Controllo giochi."));
                    if(system.equals("segacd")&&!BiosFiles.hasSegaCd(new File(getFilesDir(),"bios")))
                        throw new IOException(inLanguage(settings,"Sega CD needs a BIOS. Put bios_CD_U.bin, bios_CD_E.bin or bios_CD_J.bin in a selected folder, then run Game check.","Sega CD braucht ein BIOS. Lege bios_CD_U.bin, bios_CD_E.bin oder bios_CD_J.bin in einen gewählten Ordner und starte Spiele prüfen.","Sega CD necesita una BIOS. Añade bios_CD_U.bin, bios_CD_E.bin o bios_CD_J.bin a una carpeta seleccionada y ejecuta Revisar juegos.","O Sega CD precisa de uma BIOS. Coloque bios_CD_U.bin, bios_CD_E.bin ou bios_CD_J.bin em uma pasta escolhida e execute Verificação de jogos.","Sega CD a besoin d'un BIOS. Mets bios_CD_U.bin, bios_CD_E.bin ou bios_CD_J.bin dans un dossier choisi, puis lance la vérification des jeux.","Sega CD richiede un BIOS. Metti bios_CD_U.bin, bios_CD_E.bin o bios_CD_J.bin in una cartella scelta, poi avvia Controllo giochi."));
                    // A provider can have listed a BIOS that it no longer lets us read. Explain the actual fallback too.
                    if(core.equals("flycast")&&!BiosFiles.hasDreamcast(new File(getFilesDir(),"bios"))&&new JSONArray(bios).length()>0)
                        runOnUiThread(()->android.widget.Toast.makeText(this,inLanguage(settings,"No Dreamcast BIOS. Flycast uses its built-in replacement. For better compatibility, add dc_boot.bin and dc_flash.bin to a selected bios folder.","Kein Dreamcast-BIOS. Flycast nutzt seinen eingebauten Ersatz. Für bessere Kompatibilität lege dc_boot.bin und dc_flash.bin in einen gewählten bios-Ordner.","No hay BIOS de Dreamcast. Flycast usa su reemplazo integrado. Para mayor compatibilidad, añade dc_boot.bin y dc_flash.bin a una carpeta bios seleccionada.","Sem BIOS do Dreamcast. O Flycast usa a substituta embutida. Para mais compatibilidade, coloque dc_boot.bin e dc_flash.bin em uma pasta bios escolhida.","Pas de BIOS Dreamcast. Flycast utilise son remplacement intégré. Pour une meilleure compatibilité, ajoute dc_boot.bin et dc_flash.bin à un dossier bios choisi.","Nessun BIOS Dreamcast. Flycast usa il suo sostituto integrato. Per una migliore compatibilità, aggiungi dc_boot.bin e dc_flash.bin a una cartella bios scelta."),android.widget.Toast.LENGTH_LONG).show());
                    if(direct)prepareDirectDocument(document,key,name);
                    rom=direct?new File(name):set.isEmpty()?new GameCopy(this).prepare(Uri.parse(document),key,name,name+"."+id+".part",core,copyWords(settings),window)
                        :new GameCopy(this).prepareSet(Uri.parse(document),name,set,key,(int)id,core,copyWords(settings),window);
                }
                catch(SecurityException e){throw new IOException(cannotRead(settings,false),e);}
                catch(FileNotFoundException|IllegalArgumentException e){throw new IOException(cannotRead(settings,true),e);} // The storage provider's way of saying it is gone.
                finally{window.close();}
                Intent player=new Intent(this,PlayerActivity.class).putExtra("core",corePath(core)).putExtra("rom",rom.getAbsolutePath()).putExtra("system",system).putExtra("key",key).putExtra("title",title).putExtra("diagnosticAudio",getIntent().getBooleanExtra("diagnosticAudio",false)).putExtra("diagnosticAudioSeconds",getIntent().getIntExtra("diagnosticAudioSeconds",30)).putExtra("settings",settings).putExtra("diagnosticInput",getIntent().getBooleanExtra("diagnosticInput",false)).addFlags(Intent.FLAG_ACTIVITY_NO_ANIMATION);
                if(direct)player.putExtra("rom",name).putExtra("document",document);
                // Android refusing the player (it can't, but a throw here would end the app): the start ends, said.
                whenReleased(id,()->runOnUiThread(()->handOver(id,player,null)));
            }catch(GameCopy.Cancelled e){android.util.Log.i(TAG,"launch: cancelled start ended");LAUNCHES.cancel(id); // Its Cancel: back to the shelf. Home has moved on already.
            }catch(Exception e){launchError(id,inLanguage(settings,"Game couldn't start","Das Spiel konnte nicht starten","No se pudo iniciar el juego","O jogo não pôde iniciar","Le jeu n'a pas pu démarrer","Il gioco non è partito"),e);}
        },"pocket-content").start();return "";
    }
    private static GameCopy.Words copyWords(String settings){
        return new GameCopy.Words(){
            @Override public String tooBig(String size,String most){return inLanguage(settings,"This game is "+size+". This app's player loads it into memory whole and takes games up to "+most+" on this system.","Dieses Spiel hat "+size+". Der Player dieser App lädt es ganz in den Speicher und nimmt auf diesem System Spiele bis "+most+".","Este juego pesa "+size+". El emulador de esta app lo carga entero en la memoria y admite juegos de hasta "+most+" en este sistema.","Este jogo tem "+size+". O player deste app carrega o jogo inteiro na memória e aceita jogos de até "+most+" neste sistema.","Ce jeu fait "+size+". Le lecteur de cette appli le charge entièrement en mémoire et accepte les jeux jusqu'à "+most+" sur ce système.","Questo gioco pesa "+size+". Il player di questa app lo carica tutto in memoria e accetta giochi fino a "+most+" su questo sistema.");}
            @Override public String noRoom(String size,String free){return inLanguage(settings,"This game needs "+size+" free on your phone for its first start, and "+free+" is free. Make some room and start it again. Your saves are safe.","Für den ersten Start braucht dieses Spiel "+size+" freien Speicher auf deinem Handy, frei sind "+free+". Schaff Platz und starte es noch einmal. Deine Spielstände bleiben erhalten.","Para su primer inicio este juego necesita "+size+" libres en tu móvil, y hay "+free+" libres. Libera espacio e inícialo de nuevo. Tus partidas guardadas están a salvo.","Para a primeira inicialização, este jogo precisa de "+size+" livres no seu celular, e só há "+free+". Libere espaço e inicie de novo. Seus saves estão seguros.","Ce jeu a besoin de "+size+" libres sur ton téléphone pour son premier démarrage, et il en reste "+free+". Fais de la place et relance-le. Tes sauvegardes sont en sécurité.","Per il primo avvio questo gioco ha bisogno di "+size+" liberi sul telefono, e ne sono liberi "+free+". Libera spazio e riavvialo. I tuoi save sono al sicuro.");}
            @Override public String outside(){return inLanguage(settings,"This game's .cue or .m3u names a file outside its folder. Put it and all its files in one folder and start the game again.","Die .cue- oder .m3u-Datei dieses Spiels nennt eine Datei außerhalb ihres Ordners. Leg sie mit allen ihren Dateien in einen Ordner und starte das Spiel noch einmal.","El .cue o .m3u de este juego nombra un archivo fuera de su carpeta. Ponlo con todos sus archivos en una carpeta e inicia el juego de nuevo.","O .cue ou .m3u deste jogo aponta para um arquivo fora da pasta dele. Coloque-o com todos os arquivos em uma única pasta e inicie o jogo de novo.","Le .cue ou .m3u de ce jeu cite un fichier hors de son dossier. Mets-le avec tous ses fichiers dans un seul dossier et relance le jeu.","Il .cue o .m3u di questo gioco indica un file fuori dalla sua cartella. Mettilo con tutti i suoi file in un'unica cartella e riavvia il gioco.");}
            @Override public String full(){return inLanguage(settings,"Your phone's storage is full. Make some room and start the game again. Your saves are safe.","Der Speicher deines Handys ist voll. Schaff Platz und starte das Spiel noch einmal. Deine Spielstände bleiben erhalten.","El almacenamiento de tu móvil está lleno. Libera espacio e inicia el juego de nuevo. Tus partidas guardadas están a salvo.","O armazenamento do seu celular está cheio. Libere espaço e inicie o jogo de novo. Seus saves estão seguros.","Le stockage de ton téléphone est plein. Fais de la place et relance le jeu. Tes sauvegardes sont en sécurité.","La memoria del telefono è piena. Libera spazio e riavvia il gioco. I tuoi save sono al sicuro.");}
        };
    }
    /** Install only known BIOS names, to the private system folder. Unreadable copies preserve any kept BIOS. */
    private void copyBios(JSONArray bios) throws org.json.JSONException {
        File folder=new File(getFilesDir(),"bios");
        for(int i=0;i<bios.length();i++){
            String name=bios.getJSONObject(i).getString("name");
            try(InputStream in=getContentResolver().openInputStream(Uri.parse(bios.getJSONObject(i).getString("uri")))){
                BiosFiles.install(folder,name,in);
                android.util.Log.i(TAG,"bios: "+name+" ready");
            }catch(IOException|RuntimeException e){android.util.Log.w(TAG,"bios: "+name+" not copied: "+e.getMessage());}
        }
    }
    /** The bar of a big game's first start: Cancel or Back stops the copy, the screen stays on meanwhile. Shown at its first report. */
    private final class CopyWindow implements GameCopy.Progress {
        private final String title,settings;
        private final long attempt;
        // Test only (`slowCopy` launch extra, milliseconds a block, as `insertRehearsal`): a provider that takes its time.
        private final int slowCopy=getIntent().getIntExtra("slowCopy",0);
        private final long began=android.os.SystemClock.elapsedRealtime();
        private volatile boolean stop,open;
        private long drawn;
        private AlertDialog dialog;
        private android.widget.ProgressBar bar;
        private android.widget.TextView line;
        CopyWindow(String title,String settings,long attempt){this.title=title;this.settings=settings;this.attempt=attempt;}
        @Override public boolean current(){return !stop&&launchCurrent(attempt);}
        @Override public boolean at(long done,long total,boolean big){
            if(slowCopy>0)android.os.SystemClock.sleep(slowCopy);
            if(!big)return current();
            long now=android.os.SystemClock.elapsedRealtime();
            boolean first=!open;
            if(first&&now-began<COPY_BAR_AFTER_MS)return current();
            if(first||now-drawn>=250){
                drawn=now;open=true;
                long left=total>0&&done>0&&now-began>=2000?(total-done)*(now-began)/done/1000+1:-1;
                String of=total>0?GameCopy.shown(done)+inLanguage(settings," of "," von "," de "," de "," sur "," di ")+GameCopy.shown(total):GameCopy.shown(done);
                String text=left>=0?of+inLanguage(settings," · about "," · noch etwa "," · unos "," · cerca de "," · encore environ "," · ancora circa ")+(left>=90?(left+30)/60+" min":left+" s"):of;
                int percent=total>0?(int)(done*1000/total):0;
                runOnUiThread(()->draw(first,total>0,percent,text));
            }
            return current();
        }
        private void draw(boolean first,boolean known,int percent,String text){
            if(first&&dialog==null&&!isFinishing()){
                bar=new android.widget.ProgressBar(PocketBase.this,null,android.R.attr.progressBarStyleHorizontal);
                bar.setMax(1000);bar.setIndeterminate(!known);
                line=new android.widget.TextView(PocketBase.this);
                android.widget.TextView about=new android.widget.TextView(PocketBase.this);
                about.setText(inLanguage(settings,"The first start copies this big game into the app's own storage. After that it starts without this wait.","Beim ersten Start kommt dieses große Spiel in den Speicher der App, danach startet es ohne Warten.","El primer inicio copia este juego grande al almacenamiento de la app. Después arranca sin esta espera.","Na primeira inicialização, este jogo grande é copiado para o armazenamento do app. Depois ele inicia sem essa espera.","Au premier démarrage, ce gros jeu est copié dans le stockage de l'appli. Ensuite, il démarre sans cette attente.","Il primo avvio copia questo grande gioco nella memoria dell'app. Poi parte senza questa attesa."));
                android.widget.LinearLayout box=new android.widget.LinearLayout(PocketBase.this);
                box.setOrientation(android.widget.LinearLayout.VERTICAL);
                int pad=(int)(20*getResources().getDisplayMetrics().density);
                box.setPadding(pad,pad/2,pad,0);
                box.addView(about);box.addView(bar);box.addView(line);
                dialog=new AlertDialog.Builder(PocketBase.this).setTitle(title).setView(box)
                    .setNegativeButton(inLanguage(settings,"Cancel","Abbrechen","Cancelar","Cancelar","Annuler","Annulla"),(d,w)->stop=true).setOnCancelListener(d->stop=true).create();
                dialog.setCanceledOnTouchOutside(false);
                dialog.getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
                dialog.show();
                android.util.Log.i(TAG,"copy: bar shown");
            }
            if(bar!=null){bar.setProgress(percent);line.setText(text);}
        }
        void close(){runOnUiThread(()->{if(dialog!=null&&dialog.isShowing())dialog.dismiss();});android.util.Log.i(TAG,"copy: "+(open?"window ":"")+(android.os.SystemClock.elapsedRealtime()-began)+" ms");}
    }
    public String directGameReason(String document,String core,String name,String parts){
        String reason=GameDirect.probe(this,Uri.parse(document),core,name,Boolean.parseBoolean(parts));
        return reason==null?"":reason;
    }
    /** Room for a first copy of this game (`document_check::Host`); -1: it has one. */
    public String roomForCopy(String key){return Long.toString(new GameCopy(this).room(key));}
    /** The player's language: Settings' choice ("language", an older version's "german"), else the phone's. English for any other. */
    private static String inLanguage(String settings,String english,String german,String spanish,String portuguese,String french,String italian) {
        String system=java.util.Locale.getDefault().getLanguage();
        boolean de=settings.contains("\"language\":\"de\"")||settings.contains("\"german\":true");
        boolean es=settings.contains("\"language\":\"es\"");
        boolean pt=settings.contains("\"language\":\"pt\"");
        boolean fr=settings.contains("\"language\":\"fr\"");
        boolean it=settings.contains("\"language\":\"it\"");
        // Korean, Chinese, Vietnamese and Japanese have no lines here yet: chosen, they are English (not the phone's language).
        boolean chosen=de||es||pt||fr||it||settings.contains("\"language\":\"en\"")||settings.contains("\"language\":\"ko\"")||settings.contains("\"language\":\"zh\"")||settings.contains("\"language\":\"vi\"")||settings.contains("\"language\":\"ja\"")||settings.contains("\"german\":false");
        if(de||(!chosen&&system.equals("de")))return german;
        if(pt||(!chosen&&system.equals("pt")))return portuguese;
        if(fr||(!chosen&&system.equals("fr")))return french;
        if(it||(!chosen&&system.equals("it")))return italian;
        return es||(!chosen&&system.equals("es"))?spanish:english;
    }
    /** Nothing was replaced: the copy before this start, the moments and the in-game saves are as they were. */
    private static String cannotRead(String settings,boolean gone) {
        if(gone)return inLanguage(settings,"This game's file isn't in its folder any more. Your moment and your saves are safe; put the file back to carry on.","Die Datei des Spiels ist nicht mehr in seinem Ordner. Dein Moment und deine Spielstände bleiben erhalten; leg die Datei zurück, dann geht es weiter.","El archivo de este juego ya no está en su carpeta. Tu momento y tus partidas guardadas siguen a salvo; vuelve a poner el archivo para continuar.","O arquivo deste jogo não está mais na pasta dele. Seu momento e seus saves estão seguros; coloque o arquivo de volta para continuar.","Le fichier de ce jeu n'est plus dans son dossier. Ton instant et tes sauvegardes sont en sécurité\u00a0; remets le fichier pour continuer.","Il file di questo gioco non è più nella sua cartella. Il tuo momento e i tuoi save sono al sicuro; rimetti il file al suo posto per continuare.");
        return inLanguage(settings,"Android no longer lets pocket-ui read this file. Choose its folder again in Settings. Your moment and your saves are safe.","Android lässt pocket-ui diese Datei nicht mehr lesen. Wähle den Ordner in den Einstellungen unter „ROM-Ordner“ noch einmal. Dein Moment und deine Spielstände bleiben erhalten.","Android ya no deja que pocket-ui lea este archivo. Vuelve a elegir su carpeta en Ajustes. Tu momento y tus partidas guardadas siguen a salvo.","O Android não deixa mais o pocket-ui ler este arquivo. Escolha a pasta dele de novo em Configurações. Seu momento e seus saves estão seguros.","Android ne laisse plus pocket-ui lire ce fichier. Choisis de nouveau son dossier dans les paramètres. Ton instant et tes sauvegardes sont en sécurité.","Android non lascia più leggere questo file a pocket-ui. Scegli di nuovo la sua cartella in Impostazioni. Il tuo momento e i tuoi save sono al sicuro.");
    }
    /**
     * Called by Rust with a profile id and document URI. No URI is converted into a fake filesystem path. `preferred` is
     * the app chosen in Settings → Plays with ("": the first one on the phone).
     */
    public String launchGame(String attempt, String document, String relative, String profile, String preferred) {
        final long id = Long.parseLong(attempt);
        if (!LAUNCHES.begin(id)) return BUSY;
        launchStep("pocket-launch", id, () -> {
            Intent intent = EmulatorIntents.create(this, Uri.parse(document), relative, profile, preferred);
            intent.addFlags(Intent.FLAG_ACTIVITY_NO_ANIMATION);
            whenReleased(id, () -> runOnUiThread(() -> {
                if (handOver(id, intent, "open")) android.util.Log.i(TAG, "launch profile=" + profile + " ROM=" + document);
            }));
        });
        return "";
    }
    // Convert stick/hat transitions once, leaving repeat and navigation to Android key dispatch.
    @Override public boolean onGenericMotionEvent(MotionEvent event) {
        if ((event.getSource() & InputDevice.SOURCE_JOYSTICK) != 0 && event.getAction() == MotionEvent.ACTION_MOVE) {
            int next = StickKeys.direction(event.getAxisValue(MotionEvent.AXIS_HAT_X), event.getAxisValue(MotionEvent.AXIS_HAT_Y), event.getAxisValue(MotionEvent.AXIS_X), event.getAxisValue(MotionEvent.AXIS_Y));
            sendStickKeys(stickKeys.update(event.getDeviceId(), next));
            return true;
        }
        return super.onGenericMotionEvent(event);
    }
    @Override protected void onResume() {
        // The game's brightness first: the native side reads the levels again when it hears of the resume (`brightness_changed_elsewhere`).
        if (ownsBrightness()) adoptGameBrightness();
        super.onResume();
        immersive();
        ((android.hardware.input.InputManager)getSystemService(Context.INPUT_SERVICE)).registerInputDeviceListener(padListener, null);
        if (ownsBrightness() && storedBrightness() >= 0) applyBrightness(storedBrightness());
        // A film or a song on its way has the sound: asking for it here would pause it.
        if (MediaBridge.active()) return;
        AudioManager audio = (AudioManager)getSystemService(Context.AUDIO_SERVICE);
        focusRequest = new android.media.AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT_MAY_DUCK)
            .setAudioAttributes(new android.media.AudioAttributes.Builder().setUsage(android.media.AudioAttributes.USAGE_GAME)
                .setContentType(android.media.AudioAttributes.CONTENT_TYPE_SONIFICATION).build())
            .setOnAudioFocusChangeListener(change -> audioFocus = change > 0).build();
        audioFocus = audio.requestAudioFocus(focusRequest) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED;
    }
    @Override protected void onPause() {
        audioFocus = false;
        if (focusRequest != null) ((AudioManager)getSystemService(Context.AUDIO_SERVICE)).abandonAudioFocusRequest(focusRequest);
        ((android.hardware.input.InputManager)getSystemService(Context.INPUT_SERVICE)).unregisterInputDeviceListener(padListener);
        sendStickKeys(stickKeys.releaseAll());
        super.onPause();
    }
    // Android extras (Settings → System → Android extras, docs/ANDROID-EXTRAS.md; Extras.java): what the page shows, and its presses.
    public String extrasStatus() { return Extras.status(this); }
    public String extrasAction(String what, String arg) { return Extras.action(this, what, arg); }
}
