package xyz.pocketui.app;

import android.app.Activity;
import android.app.AlertDialog;
import android.os.Bundle;
import android.opengl.GLSurfaceView;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.media.AudioManager;
import javax.microedition.khronos.egl.EGLConfig;
import javax.microedition.khronos.opengles.GL10;

/** pocket-core's own EGL/GLES 3 Activity. Every core call stays on the GL thread. */
public final class PlayerActivity extends Activity {
    static { System.loadLibrary("pocket_core_android"); }
    /** Set by SecondDisplay.prepareSecondaryLaunch when this player was launched on a secondary display (`Play on: Lower screen`). */
    static final String EXTRA_SECONDARY_DISPLAY = "secondaryDisplay";
    static final String EXTRA_RETURN_DISPLAY = "returnDisplay";
    static final String EXTRA_LAUNCH_ID = "launchId";
    static final String EXTRA_SESSION_TOKEN = "sessionToken";
    static final String EXTRA_SESSION_MESSENGER = "sessionMessenger";
    private boolean launchedSecondary;
    private int launchedDisplayId = -1;
    private int returnDisplay = android.view.Display.DEFAULT_DISPLAY;
    private long launchId;
    private String sessionToken;
    private android.os.Messenger sessionMessenger;
    private final android.os.Binder processToken = new android.os.Binder();
    private final DisplayGuard.PlayerExitGuard exitGuard = new DisplayGuard.PlayerExitGuard();
    /** The one way into `nativeCreate`: every exit closes it before it reports (DisplayGuard.CoreGate). */
    private final DisplayGuard.CoreGate coreGate = new DisplayGuard.CoreGate();
    private volatile boolean glPaused = true;
    private android.hardware.display.DisplayManager secondaryDisplayManager;
    private android.hardware.display.DisplayManager.DisplayListener secondaryDisplayListener;
    private GLSurfaceView surface;
    private SemanticView semantics;
    private android.media.AudioFocusRequest focus;
    private AudioRoute.DisconnectWatch audioDisconnect;
    private volatile boolean ready;
    private volatile boolean tornDown;
    private volatile boolean teardownStopped;
    private final PlayerSlot.Handle slotHandle = this::teardownForReplacement;
    private AlertDialog startError;
    private volatile boolean paused;
    private boolean hapticsEnabled;
    private android.view.ScaleGestureDetector pinch;
    private android.hardware.input.InputManager inputs;
    private final android.hardware.input.InputManager.InputDeviceListener inputListener = new android.hardware.input.InputManager.InputDeviceListener(){
        public void onInputDeviceAdded(int id){controllersChanged(false);}
        public void onInputDeviceChanged(int id){controllersChanged(true,id);}
        public void onInputDeviceRemoved(int id){controllersChanged(true,id);}
    };
    private final java.util.Set<Integer> gamepads=new java.util.HashSet<>();
    private void controllersChanged(boolean interrupted){controllersChanged(interrupted,-1);}
    private void controllersChanged(boolean interrupted,int changedId){
        java.util.Set<Integer> now=new java.util.HashSet<>();
        for(int id:android.view.InputDevice.getDeviceIds()){
            android.view.InputDevice d=android.view.InputDevice.getDevice(id);
            if(d!=null&&!d.isVirtual()&&((d.getSources()&android.view.InputDevice.SOURCE_GAMEPAD)==android.view.InputDevice.SOURCE_GAMEPAD||(d.getSources()&android.view.InputDevice.SOURCE_JOYSTICK)==android.view.InputDevice.SOURCE_JOYSTICK))now.add(id);
        }
        final boolean changed=!gamepads.equals(now);
        if(interrupted&&!changed&&!gamepads.contains(changedId))return;
        gamepads.clear();gamepads.addAll(now);
        final boolean connected=!now.isEmpty();
        orientFor(connected);
        sendRoster();
        // A TV never shows the touch controls, also once its last pad is gone (it has no touch screen, `hasGamepad`).
        final boolean noTouch=connected||Tv.isTelevision(this);
        queuePlayer(()->nativeControllers(noTouch,interrupted));surface.requestRender();
    }
    /** One line a gamepad (`id, descriptor, name, vendor, product, vibrator[, external]`, tab-separated): who is which player is Rust's business (`android_pads`). */
    static String rosterLine(android.view.InputDevice d){
        return InputRoster.line(d,vibrator(d));
    }
    /** The pad's own vibrator, "1" or "0": a handheld's built-in pad has none (its motor is the handheld's,
     *  `android_pads::rumble_targets`); "?" when Android wouldn't say (no guess that shakes the handheld). */
    static String vibrator(android.view.InputDevice d){
        try{
            if(android.os.Build.VERSION.SDK_INT>=31)return d.getVibratorManager().getVibratorIds().length>0?"1":"0";
            android.os.Vibrator v=d.getVibrator();return v!=null&&v.hasVibrator()?"1":"0";
        }catch(RuntimeException e){return "?";}
    }
    /** `diagnosticInput` launch extra: the keys and triggers as Android delivers them go to the log (tag PocketInput). */
    private boolean diagnosticInput,lastTriggers;
    private volatile String rosterText="";
    /** A pad that appears is reported as added, then changed a moment later: the roster goes out once things are quiet. */
    private final android.os.Handler rosterHandler=new android.os.Handler(android.os.Looper.getMainLooper());
    private final Runnable rosterJob=()->{
        StringBuilder text=new StringBuilder();
        for(int id:new java.util.TreeSet<>(gamepads)){android.view.InputDevice d=android.view.InputDevice.getDevice(id);if(d!=null)text.append(rosterLine(d)).append('\n');}
        rosterText=text.toString();
        queuePlayer(()->nativeRoster(rosterText));
    };
    private void sendRoster(){rosterHandler.removeCallbacks(rosterJob);rosterHandler.postDelayed(rosterJob,250);}
    private native void nativeRoster(String roster);
    private native void nativeControllers(boolean connected,boolean interrupted);
    /** Whether an accessibility service listens (TalkBack, Switch Access, UI tests): only then the player gathers what is on screen. */
    private native void nativeAccessibility(boolean on);
    private android.view.accessibility.AccessibilityManager accessibility;
    private final android.view.accessibility.AccessibilityManager.AccessibilityStateChangeListener accessibilityListener=on->{nativeAccessibility(on);
        // A paused game draws only when asked: a service that starts now gets the menu's tree at once.
        GLSurfaceView s=this.surface;if(s!=null)s.requestRender();};
    private int orientation=android.content.pm.ActivityInfo.SCREEN_ORIENTATION_FULL_SENSOR;
    /** As the launcher's `orientFor`: with a controller (a handheld's own counts) the game stays the long way round; a square panel follows the system (`Orientation`). UI thread. */
    private void orientFor(boolean controller){
        int wanted=Orientation.wanted(controller,false,false,Orientation.squareDisplay(this));
        if(wanted!=orientation){orientation=wanted;setRequestedOrientation(wanted);}
    }
    private native void nativeZoom(float factor);
    private native boolean nativeVolumeKey(boolean up);
    private native boolean nativeBrightnessKey(boolean up);
    /** START or HOME held: a volume key is the brightness (VolumeCombo). */
    private final VolumeCombo volumeCombo=new VolumeCombo();
    private volatile int safeLeft,safeTop,safeRight,safeBottom,holeLeft,holeTop,holeRight,holeBottom;
    private native String nativeCreate(String core,String rom,String system,String key,String title);
    private native String nativeTranslate(String text);
    private native int nativeFrame(int width,int height,float density,float fontScale,int left,int top,int right,int bottom,int holeLeft,int holeTop,int holeRight,int holeBottom);
    private native boolean nativeKey(int key,boolean down,boolean controller,int device,long uptimeMs);
    private native boolean nativeSystemBack(long uptimeMs);
    private native void nativeBackCanceled(long uptimeMs);
    private native void nativeBackGestureProgress();
    private native boolean nativeAnalog(float x,float y,float rx,float ry,float hatX,float hatY,float lt,float rt,int device);
    private native boolean nativeTouch(int id,float x,float y,int phase);
    private native void nativeSuspend();
    private native void nativeStop(boolean hasContext);
    private native boolean nativeIsAlive();
    private native void nativeFocusLost();
    private native void nativeTeardown();
    /** Android replaced the EGL context under the running game: ends the session without the old context (GL thread). */
    private native void nativeContextLost();
    /** A dual-screen handheld's lower display (PlayerSecond, android/player/src/player_lower.rs); GL thread. */
    private native void nativeLowerOpen(String mode,String picture);
    private native int nativeLowerState();
    /** The first four slots for the paused deck, their fingerprint first (lower_deck::slot_snapshot). */
    private native String nativeLowerSlots();
    /** What a tap on the paused deck did (lower_deck::tapped): 0 nothing, 1 Continue, 2 a slot saved, 3 swapped, 4 confirmation opened. */
    /** `slots`: the fingerprint of the slots the deck showed (PlayerSecond's snapshot), so a tap acts on those. */
    private native int nativeLowerTap(float x,float y,long slots);
    /** The lower display while this game runs, null without one (the view names it in the launch). */
    private PlayerSecond lower;
    private native void nativeQuietAudio();
    private native void nativeHeadphonesDisconnectedNow();
    private native void nativeHeadphonesDisconnected();
    private native boolean nativeForeground(boolean screenWasOff);
    private final java.util.concurrent.atomic.AtomicInteger foregroundRequest = new java.util.concurrent.atomic.AtomicInteger();
    private boolean deferredSuspend; // GL thread only
    private boolean hasCurrentContext() {
        return !android.opengl.EGL14.EGL_NO_CONTEXT.equals(android.opengl.EGL14.eglGetCurrentContext());
    }
    private void queuePlayer(Runnable event) {
        GLSurfaceView s = surface;
        if (s == null) return;
        s.queueEvent(() -> {
            if (ready && hasCurrentContext()) event.run();
        });
    }
    private void queueSuspend() {
        surface.queueEvent(() -> {
            if (!ready) return;
            if (hasCurrentContext()) nativeSuspend();
            else {
                deferredSuspend = true;
                nativeQuietAudio();
            }
        });
    }
    private void leaveLostContext() {
        ready = false;
        android.util.Log.w("PocketMvp", "player: EGL context replaced; returning to the shelf");
        runOnUiThread(() -> {
            // nativeContextLost already ended the core on the GL thread, its saves settled and noted.
            endSecondarySession("lost context", true);
            finish();
            // The old core may still have an emulation thread with invalid GL
            // state. This Activity is alone in the :player process.
            android.os.Process.killProcess(android.os.Process.myPid());
        });
    }
    /** The core can't be taken down any more: this window and its session end, then the process, without another call into
     *  the core. Called on the GL thread with everything of the game already on the card. */
    String endStuckCore() {
        ready = false;
        tornDown = true;
        coreGate.close();
        android.util.Log.w("PocketMvp", "player: the core can't be ended, the process goes");
        final java.util.concurrent.CountDownLatch left = new java.util.concurrent.CountDownLatch(1);
        runOnUiThread(() -> {
            endSecondarySession("stuck core", true);
            finish();
            left.countDown();
        });
        // The UI thread may itself be waiting for this one (`teardownCoreBounded`).
        try { left.await(1, java.util.concurrent.TimeUnit.SECONDS); }
        catch (InterruptedException e) { Thread.currentThread().interrupt(); }
        android.os.Process.killProcess(android.os.Process.myPid());
        return "";
    }
    /** Hands `:handheld` this process's death watch for the launch before anything here may block or end the process
     *  (`PlayerSlot.activate`), so a player that dies before `MSG_PLAYER_STARTED` still ends the session. */
    private void reportSecondaryAttached() {
        if (!launchedSecondary || sessionMessenger == null || launchId == 0L || sessionToken == null) return;
        android.os.Message msg = android.os.Message.obtain(null, SecondDisplay.MSG_PLAYER_ATTACHED);
        android.os.Bundle data = new android.os.Bundle();
        data.putLong(SecondDisplay.KEY_LAUNCH_ID, launchId);
        data.putString(SecondDisplay.KEY_SESSION_TOKEN, sessionToken);
        data.putBinder(SecondDisplay.KEY_PROCESS_BINDER, processToken);
        msg.setData(data);
        try { sessionMessenger.send(msg); }
        catch (android.os.RemoteException e) { android.util.Log.w("PocketMvp", "player: failed to hand over the process watch", e); }
    }
    /** Reports concrete taskId and process Binder token to `:handheld` over the unexported internal Messenger. */
    private void reportSecondaryStarted() {
        if (!launchedSecondary || sessionMessenger == null || launchId == 0L || sessionToken == null) return;
        android.os.Message msg = android.os.Message.obtain(null, SecondDisplay.MSG_PLAYER_STARTED);
        android.os.Bundle data = new android.os.Bundle();
        data.putLong(SecondDisplay.KEY_LAUNCH_ID, launchId);
        data.putString(SecondDisplay.KEY_SESSION_TOKEN, sessionToken);
        data.putInt(SecondDisplay.KEY_TASK_ID, getTaskId());
        data.putInt(SecondDisplay.KEY_DISPLAY_ID, activityDisplay().getDisplayId());
        data.putBinder(SecondDisplay.KEY_PROCESS_BINDER, processToken);
        msg.setData(data);
        try { sessionMessenger.send(msg); }
        catch (android.os.RemoteException e) { android.util.Log.w("PocketMvp", "player: failed to report secondary start", e); }
    }
    /**
     * Tears down the running core on the GL thread within a bounded budget so save locks and writes finish first.
     * Returns true ONLY once `nativeTeardown()` actually returned cleanly (or when no core was ever created).
     * Never marks teardown confirmed when GL is paused, `nativeTeardown()` throws, or the wait times out.
     */
    private boolean teardownCoreBounded() {
        final GLSurfaceView s = surface;
        // Closes the way into nativeCreate and waits out a creation already running before deciding.
        DisplayGuard.CoreGate.State core = coreGate.settle(DisplayGuard.NATIVE_FLUSH_BUDGET_MS);
        if (core == DisplayGuard.CoreGate.State.BUSY) {
            android.util.Log.w("PocketMvp", "player: core creation still running at exit");
            return false;
        }
        return exitGuard.confirmTeardown(false, core == DisplayGuard.CoreGate.State.CORE, s != null && !glPaused, () -> {
            final java.util.concurrent.CountDownLatch done = new java.util.concurrent.CountDownLatch(1);
            final java.util.concurrent.atomic.AtomicBoolean succeeded = new java.util.concurrent.atomic.AtomicBoolean(false);
            s.queueEvent(() -> {
                try {
                    nativeTeardown();
                    coreGate.tornDown();
                    succeeded.set(true);
                } catch (Throwable t) {
                    android.util.Log.w("PocketMvp", "player: nativeTeardown", t);
                } finally {
                    done.countDown();
                }
            });
            try {
                if (!done.await(DisplayGuard.NATIVE_FLUSH_BUDGET_MS, java.util.concurrent.TimeUnit.MILLISECONDS)) {
                    android.util.Log.w("PocketMvp", "player: core teardown exceeded budget");
                    return false;
                }
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                return false;
            }
            return succeeded.get();
        });
    }
    /**
     * Unified idempotent secondary-display exit used for normal quit, start error, lost EGL context, display removal,
     * and Activity destruction:
     * 1. Confirms core teardown first (releasing core and save lock). If teardown cannot be confirmed (GL paused,
     *    timeout, or exception), returns false WITHOUT sending `MSG_PLAYER_ENDED` so the caller terminates `:player`
     *    and lets `linkToDeath` confirm process death instead.
     * 2. Acknowledges session end ONCE over the app-internal unexported Messenger with `(launchId, sessionToken)`.
     * 3. Separately hands window focus back to `HandheldActivity` on `returnDisplay` (without trusting any Activity extra),
     *    marking shelf return ONLY after a return start attempt actually succeeded.
     */
    private boolean endSecondarySession(String reason, boolean coreAlreadyTornDown) {
        // Every exit closes the way into nativeCreate first, also without a second display.
        coreGate.close();
        if (!launchedSecondary) return true;
        boolean confirmed = coreAlreadyTornDown
            ? exitGuard.confirmTeardown(true, false, false, null)
            : teardownCoreBounded();
        if (!confirmed) {
            android.util.Log.w("PocketMvp", "player: withholding MSG_PLAYER_ENDED (" + reason + ") until process death");
            return false;
        }
        if (exitGuard.tryClaimEndAck() && sessionMessenger != null && launchId != 0L && sessionToken != null) {
            android.os.Message msg = android.os.Message.obtain(null, SecondDisplay.MSG_PLAYER_ENDED);
            android.os.Bundle data = new android.os.Bundle();
            data.putLong(SecondDisplay.KEY_LAUNCH_ID, launchId);
            data.putString(SecondDisplay.KEY_SESSION_TOKEN, sessionToken);
            data.putInt(SecondDisplay.KEY_TASK_ID, getTaskId());
            data.putString(SecondDisplay.KEY_REASON, reason);
            msg.setData(data);
            try { sessionMessenger.send(msg); }
            catch (android.os.RemoteException e) { android.util.Log.w("PocketMvp", "player: failed to acknowledge secondary end", e); }
        }
        if (!exitGuard.needsShelfReturn()) return true;
        android.content.Intent back = new android.content.Intent(this, HandheldActivity.class)
            .addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK
                | android.content.Intent.FLAG_ACTIVITY_SINGLE_TOP
                | android.content.Intent.FLAG_ACTIVITY_REORDER_TO_FRONT
                | android.content.Intent.FLAG_ACTIVITY_NO_ANIMATION);
        android.os.Bundle options = null;
        if (returnDisplay >= 0 && android.os.Build.VERSION.SDK_INT >= 26) {
            boolean allowed = true;
            if (android.os.Build.VERSION.SDK_INT >= 29) {
                android.app.ActivityManager am = getSystemService(android.app.ActivityManager.class);
                allowed = am == null || am.isActivityStartAllowedOnDisplay(this, returnDisplay, back);
            }
            if (allowed) {
                options = android.app.ActivityOptions.makeBasic().setLaunchDisplayId(returnDisplay).toBundle();
            }
        }
        boolean primaryOk = false;
        boolean fallbackOk = false;
        try {
            if (options != null) startActivity(back, options); else startActivity(back);
            primaryOk = true;
        } catch (RuntimeException e) {
            android.util.Log.w("PocketMvp", "player: return to shelf display " + returnDisplay + " failed, retrying without options", e);
            try {
                startActivity(back);
                fallbackOk = true;
            } catch (RuntimeException fallbackErr) {
                android.util.Log.e("PocketMvp", "player: fallback return to shelf also failed", fallbackErr);
            }
        }
        exitGuard.recordShelfReturn(primaryOk, fallbackOk);
        return true;
    }
    /** The screen went off while the game was in front (onPause saw it): waking goes on with the game (`android_wake`). */
    private boolean screenWentOff;
    /** Waking goes straight back into the game over a lock screen without PIN, pattern or password, as pocket-ui OS wakes
     *  into it; a secured one stays as Android has it. Asked again before each sleep (the lock may have changed). */
    private void wakeIntoGame(){
        android.app.KeyguardManager keyguard=(android.app.KeyguardManager)getSystemService(KEYGUARD_SERVICE);
        boolean open=keyguard!=null&&!keyguard.isKeyguardSecure();
        if(android.os.Build.VERSION.SDK_INT>=27)setShowWhenLocked(open);
        else if(open)getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_SHOW_WHEN_LOCKED);
        else getWindow().clearFlags(android.view.WindowManager.LayoutParams.FLAG_SHOW_WHEN_LOCKED);
    }
    /** Open in :player itself: fd numbers belong to a process and Activity intents cannot carry file descriptors. */
    private android.os.ParcelFileDescriptor gameDocument;
    public String gameDocumentFd(){
        if(!getIntent().hasExtra("document"))return "";
        try{
            if(gameDocument==null){
                gameDocument=getContentResolver().openFileDescriptor(android.net.Uri.parse(getIntent().getStringExtra("document")),"r");
            }
            return gameDocument==null?"-1":Integer.toString(gameDocument.dup().detachFd());
        }catch(java.io.IOException|RuntimeException error){android.util.Log.w("PocketMvp","direct document unavailable",error);return "-1";}
    }
    /** The lower display is the game's while it is in front; with the game in the background Android's or the view's. */
    @Override protected void onStart(){super.onStart();if(!tornDown&&lower!=null)lower.start();}
    @Override protected void onStop(){if(lower!=null)lower.stop();super.onStop();}
    /** Another display's window took the pad's keys while the game stayed in front (PlayerSecond.topResumed). */
    @Override public void onTopResumedActivityChanged(boolean top){super.onTopResumedActivityChanged(top);if(!tornDown&&lower!=null)lower.topResumed(top);}
    private boolean teardownForReplacement(){
        if(tornDown&&teardownStopped)return true;
        android.util.Log.i("PocketMvp","player: tearing down background PlayerActivity before replacement start");
        return teardownSession(true);
    }
    private boolean teardownSession(boolean finishActivity){
        if(tornDown&&teardownStopped)return true;
        boolean firstTeardown=!tornDown;
        tornDown=true;
        coreGate.close();
        ready=false;
        if(firstTeardown){
            if(audioDisconnect!=null){
                audioDisconnect.stop(this);
                audioDisconnect=null;
            }
            if(startError!=null){
                try{startError.dismiss();}catch(RuntimeException ignored){}
                startError=null;
            }
            if(lower!=null){
                lower.end();
                lower=null;
            }
            rosterHandler.removeCallbacks(rosterJob);
        }
        boolean stopped=true;
        final GLSurfaceView gl=surface;
        if(gl!=null){
            stopped=PlayerSlot.awaitTeardown(
                ()->coreGate.isCreating()||nativeIsAlive(),
                gl::queueEvent,
                ()->nativeStop(hasCurrentContext()),
                2000L
            );
            if(!stopped){
                android.util.Log.w("PocketMvp","player: timed out waiting for old GL thread teardown");
            }
        }
        if(stopped){
            teardownStopped=true;
        }
        if(gameDocument!=null){try{gameDocument.close();}catch(java.io.IOException ignored){}gameDocument=null;}
        if(finishActivity&&!isFinishing()&&!isDestroyed()){
            finish();
        }
        return stopped;
    }
    private void abortAfterTeardownTimeout(){
        tornDown=true;
        coreGate.close();
        teardownStopped=true;
        ready=false;
        android.util.Log.e("PocketMvp","player: previous session teardown timed out; aborting start and resetting :player process");
        finish();
        // The stuck GL thread still holds process-wide libretro state (SHARED / core globals).
        // Ending this isolated :player process guarantees the next launch starts cleanly.
        android.os.Process.killProcess(android.os.Process.myPid());
    }
    private void resetProcessAfterDestroyTimeout(){
        android.util.Log.e("PocketMvp","player: onDestroy teardown timed out while core is still alive; resetting :player process");
        // Keep PlayerSlot occupied and end this isolated :player process so no later launch sees an empty slot
        // while the stuck GL thread still holds process-wide libretro state (SHARED / core globals).
        android.os.Process.killProcess(android.os.Process.myPid());
    }
    @Override protected void onDestroy(){
        if(secondaryDisplayManager!=null&&secondaryDisplayListener!=null){
            secondaryDisplayManager.unregisterDisplayListener(secondaryDisplayListener);
            secondaryDisplayListener=null;
        }
        boolean stopped=teardownSession(false);
        boolean killAfterDestroy=false;
        if(isFinishing()){
            boolean confirmed=endSecondarySession("destroy",stopped);
            if(launchedSecondary&&!confirmed&&exitGuard.shouldKillProcessOnExit()){
                killAfterDestroy=true;
            }
        }
        if(accessibility!=null)accessibility.removeAccessibilityStateChangeListener(accessibilityListener);
        super.onDestroy();
        PlayerSlot.releaseIfStopped(slotHandle,stopped,this::resetProcessAfterDestroyTimeout);
        if(killAfterDestroy){
            android.util.Log.w("PocketMvp","player: core teardown not confirmed in onDestroy; ending :player process");
            android.os.Process.killProcess(android.os.Process.myPid());
        }
    }
    /** RetroAchievements (`achievements::http::AndroidHttp`): one HTTPS request, one answer; worker threads only. */
    public String raRequest(String address, String post, String contentType, String userAgent) { return RaHttp.request(address, post, contentType, userAgent); }
    public String raDownload(String address, String destination, String userAgent) { return RaHttp.download(address, destination, userAgent); }
    public String dataPath(){return getFilesDir().getAbsolutePath();}
    /** Names the PSP files this APK carries: another one after every update of the app. */
    public String pspAssetSet(){
        try{
            android.content.pm.PackageInfo app=getPackageManager().getPackageInfo(getPackageName(),0);
            return "apk-"+app.versionCode+"-"+app.lastUpdateTime;
        }catch(android.content.pm.PackageManager.NameNotFoundException error){return "";}
    }
    /** Unpacks them into a new folder and answers its path (`player.rs` installs from it and removes it), or "!" and the reason. */
    public String preparePspAssets(){
        try{
            final android.content.res.AssetManager assets=getAssets();
            SystemAssets.sweep(getCacheDir(),System.currentTimeMillis()-3600000L);
            java.io.File folder=SystemAssets.unpack(new SystemAssets.Source(){
                public String[] list(String path)throws java.io.IOException{return assets.list(path);}
                public java.io.InputStream open(String path)throws java.io.IOException{return assets.open(path);}
            },"system/PPSSPP",getCacheDir());
            return folder.getAbsolutePath();
        }catch(java.io.IOException error){return "!"+error;}
    }
    /** The low-battery guard's reading (`player_battery.rs`, `low_battery::parse_android`): "percent,plugged" from Android's
     *  sticky battery broadcast (no receiver stays registered); "-1,0" without a battery. Any thread. */
    public String batteryLevel(){
        android.content.Intent battery=registerReceiver(null,new android.content.IntentFilter(android.content.Intent.ACTION_BATTERY_CHANGED));
        if(battery==null||!battery.getBooleanExtra(android.os.BatteryManager.EXTRA_PRESENT,true))return "-1,0";
        int level=battery.getIntExtra(android.os.BatteryManager.EXTRA_LEVEL,-1),scale=battery.getIntExtra(android.os.BatteryManager.EXTRA_SCALE,-1);
        if(level<0||scale<=0)return "-1,0";
        return Math.min(100,level*100/scale)+","+(battery.getIntExtra(android.os.BatteryManager.EXTRA_PLUGGED,0)!=0?1:0);
    }
    /** One more frame, from any thread: a paused game draws only when asked (the battery guard's news). */
    public String wakeFrame(){GLSurfaceView s=surface;if(s!=null)s.requestRender();return "";}
    /** The game came from the Handheld view (its pause menu is the handhelds', `pause_menu` in the launch's settings). */
    private boolean fromHandheld(){try{return "handheld".equals(new org.json.JSONObject(playerSettings()).optString("pause_menu"));}catch(org.json.JSONException e){return false;}}
    public String batterySaver(){return Boolean.toString(((android.os.PowerManager)getSystemService(POWER_SERVICE)).isPowerSaveMode());}
    public String fontScale(){return Float.toString(getResources().getConfiguration().fontScale);}
    public String displayDensity(){return PocketBase.displayDensityOf(this);}
    public String playerSettings(){String value=getIntent().getStringExtra("settings");return value==null?"":value;}
    /** A short tick for an on-screen button (the system's haptic setting decides whether it is felt). */
    public String haptic(){if(hapticsEnabled)runOnUiThread(()->getWindow().getDecorView().performHapticFeedback(android.view.HapticFeedbackConstants.VIRTUAL_KEY));return "";}
    /** "true" with a pad (the touch controls stay away), and always on a TV: it has no touch screen to show them on. */
    public String hasGamepad(){
        if(Tv.isTelevision(this))return "true";
        for(int id:android.view.InputDevice.getDeviceIds()){
            // A virtual device (the system's own key injector) is no pad: as controllersChanged counts them.
            android.view.InputDevice device=android.view.InputDevice.getDevice(id);if(device==null||device.isVirtual())continue;
            int sources=device.getSources();
            if((sources&android.view.InputDevice.SOURCE_GAMEPAD)==android.view.InputDevice.SOURCE_GAMEPAD ||
               (sources&android.view.InputDevice.SOURCE_JOYSTICK)==android.view.InputDevice.SOURCE_JOYSTICK)return "true";
        }
        return "false";
    }
    public String language(){return java.util.Locale.getDefault().getLanguage();}
    /** The display this player Activity is actually hosted on (display 2 when playing on the lower screen). */
    @SuppressWarnings("deprecation") private android.view.Display activityDisplay(){
        android.view.Display d=android.os.Build.VERSION.SDK_INT>=30?getDisplay():null;
        return d!=null?d:getWindowManager().getDefaultDisplay();
    }
    @SuppressWarnings("deprecation") public String displayRefreshRate(){return Float.toString(activityDisplay().getRefreshRate());}
    /** The game's rate voted to the compositor (FrameRate), kept so a new Surface (back from the background) gets it again. */
    private volatile float frameRateVote=0f;
    /** `core_pacing`: the core's frame rate to Android (FrameRate); "" when voted, else why not (the player logs it). */
    @SuppressWarnings("deprecation") public String requestFrameRate(String fps){
        float core;try{core=Float.parseFloat(fps.trim());}catch(RuntimeException e){return "core rate "+fps;}
        android.view.Display.Mode[] modes=activityDisplay().getSupportedModes();
        float[] rates=new float[modes.length];for(int i=0;i<modes.length;i++)rates[i]=modes[i].getRefreshRate();
        float vote=FrameRate.vote(android.os.Build.VERSION.SDK_INT,rates,core);
        synchronized(this){
            if(vote<=0f){
                // A rate without a vote takes back an earlier one (0: no preference), so no old rate outlives it.
                if(frameRateVote>0f){frameRateVote=0f;applyFrameRate();}
                return FrameRate.why(android.os.Build.VERSION.SDK_INT,rates,core);
            }
            frameRateVote=vote;return applyFrameRate();
        }
    }
    /** "true" when the panel has a mode of 80 Hz or more (FrameRate.fast): the player reads its rate every second. */
    @SuppressWarnings("deprecation") public String fastPanel(){
        android.view.Display.Mode[] modes=activityDisplay().getSupportedModes();
        float[] rates=new float[modes.length];for(int i=0;i<modes.length;i++)rates[i]=modes[i].getRefreshRate();
        return Boolean.toString(FrameRate.fast(rates));
    }
    /** The stored vote to the current Surface. Synchronized with requestFrameRate (GL thread) and the UI thread's
     *  surfaceCreated, so the last one to apply always applies the newest vote. */
    private synchronized String applyFrameRate(){
        float vote=frameRateVote;GLSurfaceView s=surface;
        if(android.os.Build.VERSION.SDK_INT<30)return "no vote";
        if(s==null)return "no surface";
        android.view.Surface target=s.getHolder().getSurface();
        if(target==null||!target.isValid())return "no surface";
        try{target.setFrameRate(vote,android.view.Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE);return "";}catch(RuntimeException e){return "refused: "+e.getMessage();}
    }
    /** Where a diagnostic launch leaves its audio capture: the app's own folder on shared storage, which adb reads without root. */
    public String diagnosticsPath(){java.io.File shared=getExternalFilesDir(null);return shared==null?"":shared.getAbsolutePath();}
    public String diagnosticAudio(){return Boolean.toString(getIntent().getBooleanExtra("diagnosticAudio",false));}
    public String diagnosticAudioSeconds(){return Integer.toString(Math.max(1,Math.min(240,getIntent().getIntExtra("diagnosticAudioSeconds",30))));}
    @SuppressWarnings("deprecation") public String speakerState(){return Boolean.toString(!((AudioManager)getSystemService(AUDIO_SERVICE)).isBluetoothA2dpOn());}
    public String localAudioOutput(String device){return AudioRoute.localOutput(this,device);}
    /** Game rumble (`rumble.rs`, Android's backend): `target` is a controller's InputDevice id or "motor" (the handheld's own);
     *  `magnitude` 0..65535 (0 stops), `ms` the one-shot's length the worker renews. "" when it went to a vibrator. */
    public String rumble(String target,String magnitude,String ms){return Rumble.play(this,target,Integer.parseInt(magnitude),Long.parseLong(ms));}
    /** The window's own brightness: the shelf's level it started with (onCreate), then what START/HOME + Vol set; -1 Android's. */
    private volatile int windowBrightness=-1;
    /** START/HOME + Vol in a game (`nativeBrightnessKey`): this window's brightness in percent, else Android's; "" when neither is known. */
    public String brightnessState(){int own=windowBrightness;if(own>=0)return Integer.toString(own);try{return Integer.toString(android.provider.Settings.System.getInt(getContentResolver(),android.provider.Settings.System.SCREEN_BRIGHTNESS)*100/255);}catch(Exception e){return "";}}
    /** The file a game from the handheld view leaves its brightness in: the shelf runs in another process and takes it when it is back (PocketBase.adoptGameBrightness). */
    static final String GAME_BRIGHTNESS="game-brightness";
    /** START/HOME + Vol: this window's brightness now (no permission, Android's own stays); `keep` "true" hands it back to the shelf,
     *  written whole beside the file and then moved over it, so the shelf never reads half a number. */
    public String setBrightness(String percent,String keep){
        final int value;try{value=Math.max(5,Math.min(100,Integer.parseInt(percent.trim())));}catch(RuntimeException e){return "Brightness not changed";}
        windowBrightness=value;
        runOnUiThread(()->{android.view.WindowManager.LayoutParams attrs=getWindow().getAttributes();attrs.screenBrightness=value/100f;getWindow().setAttributes(attrs);});
        if("true".equals(keep)){
            java.io.File file=new java.io.File(getFilesDir(),GAME_BRIGHTNESS),part=new java.io.File(getFilesDir(),GAME_BRIGHTNESS+".part");
            try{java.nio.file.Files.write(part.toPath(),Integer.toString(value).getBytes(java.nio.charset.StandardCharsets.US_ASCII));
                java.nio.file.Files.move(part.toPath(),file.toPath(),java.nio.file.StandardCopyOption.REPLACE_EXISTING,java.nio.file.StandardCopyOption.ATOMIC_MOVE);}
            catch(java.io.IOException|RuntimeException e){return "Brightness not kept: "+e.getMessage();}
        }
        return "";
    }
    /** The media volume for the volume keys' level bar (`volume_steps`): "index,max,muted", the device's own steps. */
    public String volumeLevels(){AudioManager a=(AudioManager)getSystemService(AUDIO_SERVICE);return a.getStreamVolume(AudioManager.STREAM_MUSIC)+","+a.getStreamMaxVolume(AudioManager.STREAM_MUSIC)+","+a.isStreamMute(AudioManager.STREAM_MUSIC);}
    /** A step of the media volume, without Android's panel: pocket-ui's level bar shows it (`nativeVolumeKey`). */
    public String setVolumeIndex(String index){try{AudioManager a=(AudioManager)getSystemService(AUDIO_SERVICE);a.setStreamVolume(AudioManager.STREAM_MUSIC,Math.max(0,Math.min(a.getStreamMaxVolume(AudioManager.STREAM_MUSIC),Integer.parseInt(index.trim()))),0);return "";}catch(RuntimeException e){return "Volume not changed: "+e.getMessage();}}
    public String volumeState(){AudioManager a=(AudioManager)getSystemService(AUDIO_SERVICE);int max=a.getStreamMaxVolume(AudioManager.STREAM_MUSIC);return (max==0?0:a.getStreamVolume(AudioManager.STREAM_MUSIC)*100/max)+","+a.isStreamMute(AudioManager.STREAM_MUSIC);}
    @SuppressWarnings("deprecation")
    @Override protected void onCreate(Bundle saved) {
        ShippedFonts.install(this); // as PocketBase: before the native code
        super.onCreate(saved); setVolumeControlStream(AudioManager.STREAM_MUSIC);
        launchedDisplayId=getIntent().getIntExtra(EXTRA_SECONDARY_DISPLAY,-1);
        launchedSecondary=launchedDisplayId>=0;
        returnDisplay=getIntent().getIntExtra(EXTRA_RETURN_DISPLAY,android.view.Display.DEFAULT_DISPLAY);
        launchId=getIntent().getLongExtra(EXTRA_LAUNCH_ID,0L);
        sessionToken=getIntent().getStringExtra(EXTRA_SESSION_TOKEN);
        sessionMessenger=getIntent().getParcelableExtra(EXTRA_SESSION_MESSENGER);
        // Tear down any paused background PlayerActivity in this :player process before creating a new
        // GLSurfaceView or PlayerSecond so core memory and the per-game flock lock are released first.
        // If teardown times out while the old session is still alive, abort before creating a second
        // GLThread or calling nativeCreate so process-wide libretro state (SHARED) is never shared concurrently.
        // The shelf watches this process before that (it may block, then end the process).
        if(!DisplayGuard.startPlayer(this::reportSecondaryAttached,()->PlayerSlot.activate(slotHandle,this::abortAfterTeardownTimeout))){
            return;
        }
        if(launchedSecondary){
            secondaryDisplayManager=(android.hardware.display.DisplayManager)getSystemService(DISPLAY_SERVICE);
            if(secondaryDisplayManager!=null){
                secondaryDisplayListener=new android.hardware.display.DisplayManager.DisplayListener(){
                    @Override public void onDisplayAdded(int id){}
                    @Override public void onDisplayChanged(int id){}
                    @Override public void onDisplayRemoved(int id){
                        if(id==launchedDisplayId){
                            android.util.Log.w("PocketMvp","player: secondary display "+id+" removed; tearing down and returning to shelf");
                            runOnUiThread(()->{
                                ready=false;
                                boolean confirmed=endSecondarySession("display removed",false);
                                finish();
                                if(!confirmed&&exitGuard.shouldKillProcessOnExit()){
                                    android.util.Log.w("PocketMvp","player: core teardown not confirmed on display removal; ending :player process");
                                    android.os.Process.killProcess(android.os.Process.myPid());
                                }
                            });
                        }
                    }
                };
                secondaryDisplayManager.registerDisplayListener(secondaryDisplayListener,new android.os.Handler(android.os.Looper.getMainLooper()));
            }
            android.view.Display target=secondaryDisplayManager!=null?secondaryDisplayManager.getDisplay(launchedDisplayId):null;
            if(!DisplayGuard.isDisplayUsable(target!=null,target!=null?target.getState():DisplayGuard.DISPLAY_STATE_OFF)){
                android.util.Log.w("PocketMvp","player: secondary display "+launchedDisplayId+" unavailable at start; ending session without loading core");
                endSecondarySession("display unavailable on start",true);
                finish();
                return;
            }
            reportSecondaryStarted();
        }
        diagnosticInput=getIntent().getBooleanExtra("diagnosticInput",false);
        orientFor("true".equals(hasGamepad()));
        getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        wakeIntoGame();
        if(android.os.Build.VERSION.SDK_INT>=28){android.view.WindowManager.LayoutParams attrs=getWindow().getAttributes();attrs.layoutInDisplayCutoutMode=android.view.WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;getWindow().setAttributes(attrs);}
        // The handheld view's brightness row holds in the game it starts (extra set by launchPath); Android's own is the default.
        int shelfBrightness=getIntent().getIntExtra("brightness",-1);
        if(shelfBrightness>=0){windowBrightness=Math.max(5,Math.min(100,shelfBrightness));android.view.WindowManager.LayoutParams attrs=getWindow().getAttributes();attrs.screenBrightness=windowBrightness/100f;getWindow().setAttributes(attrs);}
        try{hapticsEnabled=new org.json.JSONObject(playerSettings()).optBoolean("haptics",false);}catch(org.json.JSONException ignored){hapticsEnabled=false;}
        immersive();
        surface=new GLSurfaceView(this); surface.setEGLContextClientVersion(3); surface.setPreserveEGLContextOnPause(true);
        // One Presentation on Display 1 for both DS split (live EGL surface + stylus) and one-screen / pause deck + Continue.
        lower=PlayerSecond.from(this,getIntent(),playerSettings(),
            (x,y,slots)->{queuePlayer(()->{if(nativeLowerTap(x,y,slots)>0)surface.setRenderMode(GLSurfaceView.RENDERMODE_CONTINUOUSLY);});surface.requestRender();},
            task->{queuePlayer(task);surface.requestRender();});
        surface.setRenderer(new GLSurfaceView.Renderer() {
            public void onSurfaceCreated(GL10 unused,EGLConfig config) {
                if (ready) {
                    // Android replaced the EGL context under the running game: the core goes here, on this thread,
                    // without touching a GL object of the old context, before the shelf hears the game ended.
                    ready=false;
                    coreGate.close();
                    try { nativeContextLost(); coreGate.tornDown(); }
                    catch (Throwable t) { android.util.Log.w("PocketMvp", "player: nativeContextLost", t); }
                    leaveLostContext();
                    return;
                }
                if (tornDown || !coreGate.tryEnter()) return;
                String made=null;
                try {
                    made=nativeCreate(getIntent().getStringExtra("core"),getIntent().getStringExtra("rom"),getIntent().getStringExtra("system"),getIntent().getStringExtra("key"),getIntent().getStringExtra("title"));
                } finally {
                    coreGate.finished(made!=null&&made.isEmpty());
                }
                final String error=made;
                // An exit that closed the gate meanwhile waited for this creation (CoreGate.settle) and tears the core down.
                ready=error.isEmpty()&&!coreGate.isClosed();
                if(error.isEmpty()&&!ready)return;
                if(ready)nativeRoster(rosterText);
                if(ready&&lower!=null&&!lower.mode.isEmpty())nativeLowerOpen(lower.mode,lower.picture);
                // A game from the Handheld view: no Android dialog; the shelf says why in its own notice (nativeCreate left it).
                // Couldn't it be left (a full or broken app folder), the dialog stays: the shelf would have nothing to say.
                if (!ready && fromHandheld() && new java.io.File(getFilesDir(),"player-start-error").isFile()) { runOnUiThread(() -> { endSecondarySession("start error", true); finish(); }); return; }
                if (!ready) runOnUiThread(() -> {
                    if(isFinishing()||isDestroyed())return;
                    startError=new AlertDialog.Builder(PlayerActivity.this).setTitle(nativeTranslate("Game couldn't start")).setMessage(error).setPositiveButton("OK",(d,w)->{endSecondarySession("start error", true);finish();}).setOnCancelListener(d->{endSecondarySession("start error", true);finish();}).create();
                    startError.setOnKeyListener((dialog,key,event)->closeStartError(key,event));
                    startError.show();
                });
            }
            public void onSurfaceChanged(GL10 unused,int width,int height) { }
            private boolean gameVisible;
            public void onDrawFrame(GL10 unused) {
                if (tornDown || !ready) return;
                if (deferredSuspend) {
                    deferredSuspend = false;
                    nativeSuspend();
                }
                int foreground = foregroundRequest.getAndSet(0);
                if (foreground != 0 && nativeForeground(foreground == 2)) {
                    surface.setRenderMode(GLSurfaceView.RENDERMODE_CONTINUOUSLY);
                }
                int state=nativeFrame(surface.getWidth(),surface.getHeight(),getResources().getDisplayMetrics().density,getResources().getConfiguration().fontScale,safeLeft,safeTop,safeRight,safeBottom,holeLeft,holeTop,holeRight,holeBottom);
                paused=state==1||state==3;
                // Black / live DS surface while playing, the paused deck under the menu: told to the lower display only when it changes.
                final PlayerSecond below=lower;
                if (below != null && !gameVisible && state != 4 && state != 2) {
                    gameVisible = true;
                    runOnUiThread(below::gameVisible);
                }
                if(below!=null&&!below.mode.isEmpty()&&state!=2){final int shows=nativeLowerState();if(shows>=0){final String slots=(shows&PlayerSecond.SLOTS_CHANGED)!=0?nativeLowerSlots():null;final boolean lowerPaused=(shows&PlayerSecond.PAUSED)!=0;runOnUiThread(()->below.show(shows&0xf,slots,lowerPaused));if((shows&PlayerSecond.COMPANION)!=0)below.companionChanged();}}
                if (state==2) {ready=false;coreGate.close();coreGate.tornDown();runOnUiThread(()->{endSecondarySession("quit", true);finish();});}
                else if (state==1) surface.setRenderMode(GLSurfaceView.RENDERMODE_WHEN_DIRTY);
                else if (state==3) surface.setRenderMode(GLSurfaceView.RENDERMODE_CONTINUOUSLY);
            }
        });
        // A new Surface (the game back from the background) has no vote of its own: it gets the game's again (FrameRate).
        surface.getHolder().addCallback(new android.view.SurfaceHolder.Callback(){
            public void surfaceCreated(android.view.SurfaceHolder holder){if(frameRateVote>0f)applyFrameRate();}
            public void surfaceChanged(android.view.SurfaceHolder holder,int format,int width,int height){}
            public void surfaceDestroyed(android.view.SurfaceHolder holder){}
        });
        pinch=new android.view.ScaleGestureDetector(this,new android.view.ScaleGestureDetector.SimpleOnScaleGestureListener(){
            @Override public boolean onScaleBegin(android.view.ScaleGestureDetector detector){if(!paused)return false;queuePlayer(()->nativeZoom(1));surface.requestRender();return true;}
            @Override public boolean onScale(android.view.ScaleGestureDetector detector){final float factor=detector.getScaleFactor();queuePlayer(()->nativeZoom(factor));surface.requestRender();return true;}
        });
        surface.setOnTouchListener((view,event)->{
            if(paused){pinch.onTouchEvent(event);if(pinch.isInProgress())return true;}
            int action=event.getActionMasked();
            if(action==MotionEvent.ACTION_CANCEL) {queuePlayer(()->nativeTouch(-1,0,0,3));}
            else if(action==MotionEvent.ACTION_MOVE) {
                for(int i=0;i<event.getPointerCount();i++){final int id=event.getPointerId(i);final float x=event.getX(i),y=event.getY(i);queuePlayer(()->{if(nativeTouch(id,x,y,1))surface.setRenderMode(GLSurfaceView.RENDERMODE_CONTINUOUSLY);});}
            } else {int i=event.getActionIndex();final int id=event.getPointerId(i);final float x=event.getX(i),y=event.getY(i);final int phase=(action==MotionEvent.ACTION_UP||action==MotionEvent.ACTION_POINTER_UP)?2:0;
                queuePlayer(()->{if(nativeTouch(id,x,y,phase))surface.setRenderMode(GLSurfaceView.RENDERMODE_CONTINUOUSLY);});}
            surface.requestRender();return true;
        });
        if(android.os.Build.VERSION.SDK_INT>=30)getWindow().setDecorFitsSystemWindows(false);
        surface.setOnApplyWindowInsetsListener((view,insets)->{
            int[] safe=SafeInsets.read(this,insets);
            // A TV keeps 5 % clear on every edge, as the shelf does (src/tv_mode.rs, docs/ANDROID-TV.md): a TV that cuts its picture's edge cuts no menu.
            if(Tv.isTelevision(this)){android.util.DisplayMetrics m=getResources().getDisplayMetrics();int x=m.widthPixels*5/100,y=m.heightPixels*5/100;safe[0]=Math.max(safe[0],x);safe[2]=Math.max(safe[2],x);safe[1]=Math.max(safe[1],y);safe[3]=Math.max(safe[3],y);}
            safeLeft=safe[0];safeTop=safe[1];safeRight=safe[2];safeBottom=safe[3];
            int[] hole=SafeInsets.cutout(insets);
            // The pause menu keeps clear of only a phone's camera hole (player.rs `menu_view`): on a TV the same 5 % edge too.
            if(Tv.isTelevision(this))for(int i=0;i<4;i++)hole[i]=Math.max(hole[i],safe[i]);
            holeLeft=hole[0];holeTop=hole[1];holeRight=hole[2];holeBottom=hole[3];
            return insets;
        });
        setContentView(surface);
        inputs=(android.hardware.input.InputManager)getSystemService(INPUT_SERVICE);
        semantics=new SemanticView(this);addContentView(semantics,new android.view.ViewGroup.LayoutParams(-1,-1));
        accessibility=(android.view.accessibility.AccessibilityManager)getSystemService(ACCESSIBILITY_SERVICE);
        accessibility.addAccessibilityStateChangeListener(accessibilityListener);nativeAccessibility(accessibility.isEnabled());
        if(android.os.Build.VERSION.SDK_INT>=34)PocketBase.BackCallback34.register(this,()->queuePlayer(this::nativeBackGestureProgress),this::backRequested);
        else if(android.os.Build.VERSION.SDK_INT>=33)getOnBackInvokedDispatcher().registerOnBackInvokedCallback(android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT,this::backRequested);
    }
    public void publishSemantics(String json){runOnUiThread(()->{if(semantics!=null)semantics.publish(json);});}
    @SuppressWarnings("deprecation") private void immersive(){
        getWindow().getDecorView().setSystemUiVisibility(5894|1024|512|256);
        if(android.os.Build.VERSION.SDK_INT>=30){android.view.WindowInsetsController c=getWindow().getInsetsController();if(c!=null){c.hide(android.view.WindowInsets.Type.systemBars());// Transient-bar mode suppresses edge Back until the bars are revealed on Android 15.
            c.setSystemBarsBehavior(android.view.WindowInsetsController.BEHAVIOR_DEFAULT);}}
    }
    @Override public void onWindowFocusChanged(boolean focused){super.onWindowFocusChanged(focused);if(!focused){volumeCombo.reset();if(surface!=null)queuePlayer(this::nativeFocusLost);}
        if(focused)immersive();}
    @Override public boolean dispatchKeyEvent(KeyEvent event) {
        int key=event.getKeyCode();
        // An F-key our pause menu meant for another emulator never reaches the game here (EmulatorKeys.strayEmulatorKey).
        if(EmulatorKeys.strayEmulatorKey(key,event.getDeviceId()))return true;
        if(tornDown||surface==null)return super.dispatchKeyEvent(event);
        if(closeStartError(key,event))return true;
        // The volume keys step the media volume with pocket-ui's level bar over the game, as on Linux; Android's panel stays
        // away. Held, they repeat as Android repeats them. Should the game not answer (no levels), Android's own handling.
        if(key==VolumeCombo.START||key==VolumeCombo.MODE)volumeCombo.key(key,event.getAction()==KeyEvent.ACTION_DOWN);
        // A TV's volume is the TV's or the sound bar's (HDMI-CEC), as on the shelf (docs/ANDROID-TV.md).
        if((key==KeyEvent.KEYCODE_VOLUME_UP||key==KeyEvent.KEYCODE_VOLUME_DOWN)&&Tv.isTelevision(this))return super.dispatchKeyEvent(event);
        if(key==KeyEvent.KEYCODE_VOLUME_UP||key==KeyEvent.KEYCODE_VOLUME_DOWN){
            // START or HOME held: the brightness, as Linux's START + Vol and HOME + Vol, whatever the media volume allows.
            if(ready&&volumeCombo.brightness()){
                if(event.getAction()==KeyEvent.ACTION_DOWN){final boolean up=key==KeyEvent.KEYCODE_VOLUME_UP;
                    queuePlayer(()->{if(nativeBrightnessKey(up))surface.postDelayed(surface::requestRender,1500);});surface.requestRender();}
                return true;
            }
            // A device whose media volume is fixed or has no steps (or a game not up yet): Android's own handling.
            AudioManager audio=(AudioManager)getSystemService(AUDIO_SERVICE);
            if(!ready||audio.isVolumeFixed()||audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC)<=0)return super.dispatchKeyEvent(event);
            if(event.getAction()==KeyEvent.ACTION_DOWN){final boolean up=key==KeyEvent.KEYCODE_VOLUME_UP;
                // The bar goes after osd::SHOW_FOR from when the GL thread showed it; a paused game draws only when asked.
                queuePlayer(()->{if(nativeVolumeKey(up))surface.postDelayed(surface::requestRender,1500);});surface.requestRender();}
            return true;
        }
        if(event.getRepeatCount()>0&&event.getAction()==KeyEvent.ACTION_DOWN&&!(key>=KeyEvent.KEYCODE_DPAD_UP&&key<=KeyEvent.KEYCODE_DPAD_RIGHT))return true;
        final long uptimeMs=android.os.SystemClock.uptimeMillis();
        if(key==KeyEvent.KEYCODE_BACK&&event.getAction()==KeyEvent.ACTION_UP&&event.isCanceled()){queuePlayer(()->nativeBackCanceled(uptimeMs));return true;}
        if(key==KeyEvent.KEYCODE_BUTTON_MODE&&event.getAction()==KeyEvent.ACTION_UP&&event.isCanceled()){queuePlayer(this::nativeFocusLost);return true;}
        final boolean down=event.getAction()==KeyEvent.ACTION_DOWN;
        final int sources=event.getSource()|(event.getDevice()==null?0:event.getDevice().getSources());
        final boolean controller=(sources&android.view.InputDevice.SOURCE_GAMEPAD)==android.view.InputDevice.SOURCE_GAMEPAD || (sources&android.view.InputDevice.SOURCE_JOYSTICK)==android.view.InputDevice.SOURCE_JOYSTICK;
        final int device=event.getDeviceId(),scanCode=event.getScanCode();
        if(diagnosticInput&&controller)android.util.Log.i("PocketInput","key code="+key+" scan="+event.getScanCode()+" down="+down+" device="+device+" name="+(event.getDevice()==null?"":event.getDevice().getName()));
        queuePlayer(()->{if(nativeKey(key,down,controller,device,uptimeMs))surface.setRenderMode(GLSurfaceView.RENDERMODE_CONTINUOUSLY);});surface.requestRender();return true;
    }
    private float axis(MotionEvent event,int axis){
        android.view.InputDevice device=event.getDevice();
        android.view.InputDevice.MotionRange range=device==null?null:device.getMotionRange(axis,event.getSource());
        float value=event.getAxisValue(axis);return Math.abs(value)<Math.max(.12f,range==null?0:range.getFlat())?0:Math.max(-1,Math.min(1,value));
    }
    @Override public boolean onGenericMotionEvent(MotionEvent event){
        if(tornDown||surface==null)return super.onGenericMotionEvent(event);
        if((event.getSource()&android.view.InputDevice.SOURCE_JOYSTICK)!=0&&event.getAction()==MotionEvent.ACTION_MOVE){
            final float x=axis(event,MotionEvent.AXIS_X),y=axis(event,MotionEvent.AXIS_Y),rx=axis(event,MotionEvent.AXIS_Z),ry=axis(event,MotionEvent.AXIS_RZ),hx=axis(event,MotionEvent.AXIS_HAT_X),hy=axis(event,MotionEvent.AXIS_HAT_Y);
            // Analog L2/R2 (Android names them LTRIGGER/RTRIGGER or BRAKE/GAS); Rust turns them into buttons.
            final float lt=Math.max(axis(event,MotionEvent.AXIS_LTRIGGER),axis(event,MotionEvent.AXIS_BRAKE)),rt=Math.max(axis(event,MotionEvent.AXIS_RTRIGGER),axis(event,MotionEvent.AXIS_GAS));
            final int device=event.getDeviceId();
            if(diagnosticInput&&(lt>0||rt>0||lastTriggers))android.util.Log.i("PocketInput","triggers lt="+lt+" rt="+rt+" device="+device);
            lastTriggers=lt>0||rt>0;
            queuePlayer(()->{if(nativeAnalog(x,y,rx,ry,hx,hy,lt,rt,device))surface.setRenderMode(GLSurfaceView.RENDERMODE_CONTINUOUSLY);});surface.requestRender();return true;
        }
        return super.onGenericMotionEvent(event);
    }
    @Override public void onBackPressed(){backRequested();}
    private boolean closeStartError(int key,KeyEvent event){
        if(startError==null||!PlayerExitKeys.closesError(key))return false;
        if(event.getAction()==KeyEvent.ACTION_UP){startError.dismiss();endSecondarySession("start error", true);finish();}
        return true;
    }
    private void backRequested(){
        if(startError!=null){startError.dismiss();endSecondarySession("start error",true);finish();return;}
        if(tornDown||surface==null)return;
        final long uptimeMs=android.os.SystemClock.uptimeMillis();
        android.util.Log.i("PocketMvp","player system back");
        queuePlayer(()->{if(nativeSystemBack(uptimeMs))surface.setRenderMode(GLSurfaceView.RENDERMODE_CONTINUOUSLY);});surface.requestRender();
    }
    @Override public void onConfigurationChanged(android.content.res.Configuration config){super.onConfigurationChanged(config);if(surface!=null){surface.requestApplyInsets();surface.requestRender();}}
    /** Immediate headphone or Bluetooth disconnect handler: silences PCM on this thread first, then pauses on the GL thread. */
    private void onHeadphonesDisconnected(){
        if(tornDown||!ready||paused)return;
        nativeHeadphonesDisconnectedNow();
        queuePlayer(this::nativeHeadphonesDisconnected);
        GLSurfaceView s=surface;if(s!=null)s.requestRender();
    }
    @Override protected void onResume(){super.onResume();if(tornDown)return;if(lower!=null)lower.resumed(true);
        final boolean wake=screenWentOff;screenWentOff=false;
        foregroundRequest.set(wake ? 2 : 1);
        glPaused=false;
        surface.onResume();immersive();
        inputs.registerInputDeviceListener(inputListener,null);surface.requestRender();
        if(audioDisconnect!=null)audioDisconnect.stop(this);
        audioDisconnect=AudioRoute.DisconnectWatch.start(this,this::onHeadphonesDisconnected);
        // Woken over a plain lock screen: it goes, so leaving the game later lands on the shelf, not on the lock screen.
        if(wake){android.app.KeyguardManager keyguard=(android.app.KeyguardManager)getSystemService(KEYGUARD_SERVICE);if(keyguard!=null&&keyguard.isKeyguardLocked()&&!keyguard.isKeyguardSecure())keyguard.requestDismissKeyguard(this,null);}controllersChanged(false);
        AudioManager audio=(AudioManager)getSystemService(AUDIO_SERVICE);
        focus=new android.media.AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN).setAudioAttributes(new android.media.AudioAttributes.Builder().setUsage(android.media.AudioAttributes.USAGE_GAME).setContentType(android.media.AudioAttributes.CONTENT_TYPE_MUSIC).build()).setOnAudioFocusChangeListener(change->{if(change<0){queueSuspend();surface.requestRender();}}).build();audio.requestAudioFocus(focus);
    }
    @Override protected void onPause(){volumeCombo.reset();if(lower!=null)lower.resumed(false);if(inputs!=null)inputs.unregisterInputDeviceListener(inputListener);
        if(audioDisconnect!=null){audioDisconnect.stop(this);audioDisconnect=null;}
        if(tornDown){if(focus!=null)((AudioManager)getSystemService(AUDIO_SERVICE)).abandonAudioFocusRequest(focus);super.onPause();return;}
        screenWentOff=!((android.os.PowerManager)getSystemService(POWER_SERVICE)).isInteractive();
        if(screenWentOff){wakeIntoGame();android.util.Log.i("PocketMvp","player: the screen went off");}
        // GLSurfaceView.onPause waits for the GL thread: the queued save completes before its context is parked.
        queueSuspend();surface.onPause();glPaused=true;if(focus!=null)((AudioManager)getSystemService(AUDIO_SERVICE)).abandonAudioFocusRequest(focus);super.onPause();}
}
