package xyz.pocketui.app;

import android.app.Activity;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageInfo;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageManager;
import android.content.pm.Signature;
import android.net.Network;
import android.net.Uri;
import android.os.Build;
import android.os.SystemClock;
import android.provider.Settings;
import android.util.Log;
import org.json.JSONArray;
import org.json.JSONObject;
import java.io.*;
import java.net.*;
import java.security.MessageDigest;
import java.util.*;

/** Signed offers come from Rust's shared channel parser. Android owns Wi-Fi and package replacement. */
public final class UpdateInstaller {
    static final int ALLOW_INSTALL = 44;
    private static final String WIFI = "Connect to Wi-Fi to download updates. Nothing was installed.";
    private static final String DAMAGED = "The download is damaged or was changed. Nothing was installed.";
    private static final String SIGNER = "This APK has a different signing key. Nothing was installed.";
    private static final String CANCELLED = "Cancelled. Nothing was installed.";
    private static final String NETWORK = "Couldn't reach the update server. Check Wi-Fi.";
    private static final String TAG = "pocket-update";
    private static UpdateInstaller instance;
    private final Context context;
    private volatile String phase = "idle", message = "";
    private volatile long bytes, total;
    private volatile boolean cancelled;
    private volatile HttpURLConnection connection;
    private volatile File ready;
    private volatile int sessionId = -1;
    private volatile boolean committed;
    private final File installedNotice;
    private String readyVersion;
    /** Counts update attempts (guarded by this): a worker of an earlier, cancelled attempt never acts on a newer one. */
    private int attempt;

    private UpdateInstaller(Context context) {
        this.context = context.getApplicationContext();
        installedNotice = new File(context.getCacheDir(), "pocket-update-version");
        // An APK left by an app that was closed mid-update only takes space; one another view is installing stays.
        clearDownloads();
    }
    /** Downloads nobody installs any more. The views run in their own processes over one cache folder and each names
     *  its download after its process: this process's own, those of processes that have ended, and the single shared
     *  name of older versions go; a download of a view that is still running stays. */
    private void clearDownloads() {
        File[] files = context.getCacheDir().listFiles();
        if (files != null) for (File f : files) {
            java.util.regex.Matcher m = java.util.regex.Pattern.compile("pocket-update(?:-(\\d{1,9}))?\\.apk(?:\\.part)?").matcher(f.getName());
            if (!m.matches()) continue;
            String pid = m.group(1);
            if (pid == null || Integer.parseInt(pid) == android.os.Process.myPid() || !new File("/proc/" + pid).exists()) f.delete();
        }
    }
    static synchronized UpdateInstaller get(Context context) {
        if (instance == null) instance = new UpdateInstaller(context);
        return instance;
    }
    static boolean qa(Context c) {
        return (c.getApplicationInfo().flags & ApplicationInfo.FLAG_DEBUGGABLE) != 0 && c.getPackageName().startsWith("xyz.pocketui.qa.");
    }
    static String channel(Activity a) {
        String url = qa(a) ? a.getIntent().getStringExtra("updateUrl") : null;
        return url == null || url.isEmpty() ? "https://pocketui.xyz/updates/android/update.json" : url;
    }
    synchronized String takeInstalledVersion() {
        if (!installedNotice.isFile() || installedNotice.length() > 64) return "";
        try (DataInputStream in = new DataInputStream(new FileInputStream(installedNotice))) {
            byte[] value = new byte[(int)installedNotice.length()];
            in.readFully(value);
            String offered = new String(value, "UTF-8");
            if (!offered.equals(version(context))) return "";
            return installedNotice.delete() ? offered : "";
        } catch (IOException e) { return ""; }
    }
    @SuppressWarnings("deprecation") static String version(Context c) {
        try { return c.getPackageManager().getPackageInfo(c.getPackageName(), 0).versionName; }
        catch (Exception e) { return ""; }
    }
    private Network wifi() throws IOException { return wifi(false); }
    private Network wifi(boolean offlineFixture) throws IOException {
        // The app's own network when it is unmetered Wi-Fi or Ethernet, a VPN on it included (NetworkRule): not the raw
        // Wi-Fi under a VPN, which a VPN without a bypass doesn't let the app use (17.11.2026, Tailscale).
        Network n = offlineFixture ? null : NetworkRule.network(context);
        if (n != null) return n;
        throw new IOException(WIFI);
    }
    private boolean onWifi(Network n) {
        return NetworkRule.still(context, n);
    }
    private void check(Network n, boolean cancellable) throws IOException {
        if (cancellable && cancelled) throw new IOException(CANCELLED);
        if (!onWifi(n)) throw new IOException(WIFI);
    }
    private URL address(String value) throws IOException {
        URL u = new URL(value);
        if (!("https".equals(u.getProtocol()) || (qa(context) && "http".equals(u.getProtocol()))) || u.getHost().isEmpty() || u.getUserInfo() != null || u.getRef() != null)
            throw new IOException("The update server sent an address that isn't https. Nothing was changed.");
        return u;
    }
    private HttpURLConnection open(Network n, String value, long limit, boolean cancellable) throws IOException {
        URL u = address(value);
        for (int hop = 0; hop < 6; hop++) {
            check(n, cancellable);
            HttpURLConnection c = (HttpURLConnection)n.openConnection(u);
            if (cancellable) connection = c;
            c.setConnectTimeout(10000); c.setReadTimeout(10000); c.setInstanceFollowRedirects(false);
            c.setRequestProperty("Accept-Encoding", "identity"); c.setRequestProperty("Cache-Control", "no-cache");
            c.setRequestProperty("User-Agent", "pocket-ui-android");
            try {
                int status = c.getResponseCode();
                if (status >= 300 && status < 400) {
                    String next = c.getHeaderField("Location");
                    if (next == null) throw new IOException(NETWORK);
                    u = address(new URL(u, next).toString()); c.disconnect(); continue;
                }
                if (status == 404) throw new IOException("No updates published yet. A new version installs like the first one; your games and settings stay.");
                if (status != 200) throw new IOException(NETWORK);
                if (c.getContentLengthLong() > limit) throw new IOException(DAMAGED);
                return c;
            } catch (IOException e) { c.disconnect(); throw e; }
        }
        throw new IOException(NETWORK);
    }
    /** Worker-only small signed manifest / signature read, bounded before allocating. */
    String read(String url, String maximum) {
        HttpURLConnection c = null;
        try {
            long limit = Long.parseLong(maximum);
            if (limit <= 0 || limit > 1048576) throw new IOException(DAMAGED);
            Network n = wifi(); c = open(n, url, limit, false);
            long deadline = SystemClock.elapsedRealtime() + 60000;
            try (InputStream in = c.getInputStream(); ByteArrayOutputStream out = new ByteArrayOutputStream()) {
                byte[] buf = new byte[8192]; int count;
                while ((count = in.read(buf)) != -1) {
                    check(n, false);
                    if (out.size() + count > limit || SystemClock.elapsedRealtime() > deadline) throw new IOException(DAMAGED);
                    out.write(buf, 0, count);
                }
                return "OK\n" + out.toString("UTF-8");
            }
        } catch (Exception e) { return "ERR\n" + reason(e); }
        finally { if (c != null) c.disconnect(); }
    }
    String status() {
        settled();
        try { return new JSONObject().put("phase", phase).put("bytes", bytes).put("total", total).put("message", message).put("cancellable", busy() && !committed).toString(); }
        catch (Exception e) { return "{}"; }
    }
    /** Android reports an install's end to the app's main process, not to the view that started it (the handheld view
     *  runs in its own). A view still alive with its committed session gone was not replaced: the install was cancelled
     *  in Android's confirmation or failed there, so the update ends instead of staying busy. */
    private synchronized void settled() {
        if (!committed || !"installing".equals(phase) || sessionId < 0) return;
        try {
            if (context.getPackageManager().getPackageInstaller().getSessionInfo(sessionId) != null) return;
        } catch (Exception e) { return; }
        // Not fail(): right after a successful install the session is gone too, a moment before Android closes the app,
        // and the "updated" notice for the next start must stay (it only counts when that version runs).
        sessionId = -1; phase = "cancelled"; message = CANCELLED;
    }
    boolean busy() { return Arrays.asList("connecting", "downloading", "checking", "permission", "installing").contains(phase); }
    synchronized String start(Activity a, String request) {
        if (busy()) return "";
        cancelled = false; committed = false; bytes = 0; message = ""; phase = "connecting";
        final int mine = ++attempt;
        new Thread(() -> {
            try {
                JSONObject r = new JSONObject(request);
                long size = r.getLong("size"); String hash = r.getString("sha256");
                JSONArray urls = r.getJSONArray("urls");
                if (size <= 0 || size > 100000000 || !hash.matches("[0-9a-fA-F]{64}") || urls.length() == 0 || urls.length() > 4) throw new IOException(DAMAGED);
                total = size;
                // A debuggable QA identity can exercise the same no-Wi-Fi failure without disconnecting ADB.
                Network n = wifi(qa(a) && a.getIntent().getBooleanExtra("updateOffline", false));
                clearDownloads();
                if (context.getCacheDir().getUsableSpace() < size * 2 + 32 * 1024 * 1024) throw new IOException("There isn't enough space for this update. Nothing was installed.");
                // Per process: the other view's update, if one runs at the same time, keeps its own files.
                String own = "pocket-update-" + android.os.Process.myPid();
                File file = new File(context.getCacheDir(), own + ".apk.part"), apk = new File(context.getCacheDir(), own + ".apk");
                ready = file;
                Exception failure = null;
                for (int i = 0; i < urls.length(); i++) {
                    check(n, true); phase = "connecting"; bytes = 0;
                    try { download(n, urls.getString(i), file, size, hash); failure = null; break; }
                    catch (Exception e) { failure = e; file.delete(); check(n, true); }
                }
                if (failure != null) throw failure;
                phase = "checking"; check(n, true);
                // The checked download gets the name of a finished APK before Android reads it.
                synchronized (this) { if (file.renameTo(apk)) { file = apk; ready = apk; } }
                validate(file, r.getString("version"));
                readyVersion = r.getString("version");
                check(n, true);
                if (!context.getPackageManager().canRequestPackageInstalls()) askPermission(a, mine);
                else install(a, mine);
            } catch (Exception e) { failFor(mine, cancelled ? CANCELLED : reason(e)); }
        }, "pocket-update").start();
        return "";
    }
    /** Told when a download starts (true) and ends (false): the view keeps the screen on meanwhile (`Awake`, set by
     *  PocketBase). A hook, not a call into Awake, so this class still compiles alone in the JVM reader tests. */
    static volatile java.util.function.Consumer<Boolean> awake = on -> {};
    private void download(Network n, String url, File file, long size, String hash) throws Exception {
        awake.accept(true);
        try { transfer(n, url, file, size, hash); } finally { awake.accept(false); }
    }
    private void transfer(Network n, String url, File file, long size, String hash) throws Exception {
        HttpURLConnection c = open(n, url, size, true);
        try {
            MessageDigest sha = MessageDigest.getInstance("SHA-256");
            long deadline = SystemClock.elapsedRealtime() + 300000 + size * 1000 / 10240;
            phase = "downloading";
            try (InputStream in = c.getInputStream(); FileOutputStream out = new FileOutputStream(file, false)) {
                byte[] buf = new byte[65536]; int count;
                while ((count = in.read(buf)) != -1) {
                    check(n, true);
                    if (bytes + count > size) throw new IOException(DAMAGED);
                    if (SystemClock.elapsedRealtime() > deadline) throw new IOException("The download is too slow on this network. Nothing was installed. Try again on a faster Wi-Fi.");
                    out.write(buf, 0, count); sha.update(buf, 0, count); bytes += count;
                }
                out.getFD().sync();
            }
            phase = "checking";
            if (bytes != size || !hex(sha.digest()).equalsIgnoreCase(hash)) throw new IOException(DAMAGED);
        } finally { c.disconnect(); connection = null; }
    }
    static String hex(byte[] value) {
        StringBuilder out = new StringBuilder(); for (byte b : value) out.append(String.format(java.util.Locale.ROOT, "%02x", b & 255)); return out.toString();
    }
    @SuppressWarnings("deprecation") private void validate(File file, String version) throws Exception {
        PackageManager pm = context.getPackageManager();
        // GET_SIGNATURES always: Android 9 to 13 read an APK file's certificates only for that flag, and with
        // GET_SIGNING_CERTIFICATES alone return no signingInfo at all.
        int flags = PackageManager.GET_SIGNATURES | (Build.VERSION.SDK_INT >= 28 ? PackageManager.GET_SIGNING_CERTIFICATES : 0);
        PackageInfo old = pm.getPackageInfo(context.getPackageName(), flags);
        PackageInfo apk = pm.getPackageArchiveInfo(file.getAbsolutePath(), flags);
        // Size and SHA-256 already match the signed offer. When Android can't describe the file, its installer still
        // checks package, key and version itself, so this never turns into a wrong "different key".
        if (apk == null) { Log.w(TAG, "the APK's details couldn't be read here; Android's installer checks them"); return; }
        if (!context.getPackageName().equals(apk.packageName) || !version.equals(apk.versionName))
            throw new IOException("This APK isn't the offered pocket-ui update. Nothing was installed.");
        Boolean same = sameSigner(old, apk);
        if (Boolean.FALSE.equals(same)) throw new IOException(SIGNER);
        if (same == null) Log.w(TAG, "the signing keys couldn't be compared here; Android's installer checks them");
        long current = Build.VERSION.SDK_INT >= 28 ? old.getLongVersionCode() : old.versionCode;
        long candidate = Build.VERSION.SDK_INT >= 28 ? apk.getLongVersionCode() : apk.versionCode;
        if (candidate <= current) throw new IOException("This update is older than the installed app. Nothing was installed.");
    }
    /** TRUE: the APK is signed with the installed app's key, or with a newer key whose proof names it (key rotation,
     *  signature scheme v3); FALSE: another key; null: Android gave no certificates for one side. */
    @SuppressWarnings("deprecation") static Boolean sameSigner(PackageInfo installed, PackageInfo apk) {
        if (Build.VERSION.SDK_INT >= 28 && installed.signingInfo != null && apk.signingInfo != null)
            return sameSigner(digests(installed.signingInfo.getApkContentsSigners()), digests(apk.signingInfo.getApkContentsSigners()),
                apk.signingInfo.hasMultipleSigners() ? null : digests(apk.signingInfo.getSigningCertificateHistory()));
        // Both sides from the same older view (a rotated key shows its first certificate there on both sides).
        return sameSigner(digests(installed.signatures), digests(apk.signatures), null);
    }
    static Boolean sameSigner(Set<String> installed, Set<String> apk, Set<String> apkHistory) {
        if (installed == null || apk == null || installed.isEmpty() || apk.isEmpty()) return null;
        if (installed.equals(apk)) return true;
        return installed.size() == 1 && apk.size() == 1 && apkHistory != null && apkHistory.containsAll(installed);
    }
    /** SHA-256 of each certificate, as apksigner prints it; null when Android gave none. */
    static Set<String> digests(Signature[] signers) {
        if (signers == null) return null;
        Set<String> out = new HashSet<>();
        try {
            for (Signature s : signers) { if (s == null) return null; out.add(hex(MessageDigest.getInstance("SHA-256").digest(s.toByteArray()))); }
        } catch (java.security.NoSuchAlgorithmException e) { return null; }
        return out;
    }
    /** Android's "install unknown apps" page for this app. A cancel that came while the download was checked wins:
     *  the page then never opens and the update ends as cancelled. */
    private void askPermission(Activity a, int mine) throws IOException {
        synchronized (this) {
            if (cancelled || mine != attempt) throw new IOException(CANCELLED);
            phase = "permission";
            message = "Allow pocket-ui to install updates, then return here.";
        }
        a.runOnUiThread(() -> {
            if (!current(mine)) return;
            try { a.startActivityForResult(new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:" + context.getPackageName())), ALLOW_INSTALL); }
            catch (Exception e) { failFor(mine, "Android couldn't open the update installer. Nothing was installed."); }
        });
    }
    void permissionResult(Activity a) {
        final int mine;
        synchronized (this) {
            if (!"permission".equals(phase)) return;
            if (!a.getPackageManager().canRequestPackageInstalls()) { fail("Update permission wasn't granted. Nothing was installed."); return; }
            // Busy from here on: a cancel now ends this attempt through its worker, so no retry can start beside it.
            mine = attempt; phase = "installing";
        }
        new Thread(() -> { try { install(a, mine); } catch (Exception e) { failFor(mine, cancelled ? CANCELLED : reason(e)); } }, "pocket-install").start();
    }
    /** Android's last word on a session (null: installed) acts only on the update that committed that session: a late
     *  word on an earlier one, or one for the other view's process, leaves this one alone. */
    synchronized void ended(int session, String why) {
        if (sessionId < 0 || sessionId != session) return;
        if (why != null) { fail(why); return; }
        phase = "done";
    }
    private synchronized boolean current(int mine) { return mine == attempt && !cancelled; }
    /** fail() for this attempt only: a late worker of an earlier attempt leaves a newer one alone. */
    private synchronized void failFor(int mine, String why) { if (mine == attempt) fail(why); }
    private void install(Activity a, int mine) throws Exception {
        synchronized (this) {
            if (cancelled || ready == null || mine != attempt) throw new IOException(CANCELLED);
            phase = "installing"; message = "Confirm in Android. pocket-ui closes afterwards; open it again.";
        }
        PackageInstaller installer = context.getPackageManager().getPackageInstaller();
        PackageInstaller.SessionParams params = new PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL);
        params.setAppPackageName(context.getPackageName()); params.setSize(total);
        if (Build.VERSION.SDK_INT >= 31) params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_REQUIRED);
        synchronized (this) { if (cancelled) throw new IOException(CANCELLED); sessionId = installer.createSession(params); }
        try (PackageInstaller.Session session = installer.openSession(sessionId)) {
            try (InputStream in = new FileInputStream(ready); OutputStream out = session.openWrite("base.apk", 0, total)) {
                byte[] buf = new byte[65536]; int count;
                while ((count = in.read(buf)) != -1) { if (cancelled) throw new IOException(CANCELLED); out.write(buf, 0, count); }
                session.fsync(out);
            }
            synchronized (this) {
                if (cancelled) throw new IOException(CANCELLED);
                try (FileOutputStream marker = new FileOutputStream(installedNotice)) { marker.write(readyVersion.getBytes("UTF-8")); marker.getFD().sync(); }
                Intent result = new Intent(context, ResultReceiver.class).setAction(context.getPackageName() + ".UPDATE_RESULT").putExtra("updateSession", sessionId);
                int flags = PendingIntent.FLAG_UPDATE_CURRENT | (Build.VERSION.SDK_INT >= 31 ? PendingIntent.FLAG_MUTABLE : 0);
                PendingIntent callback = PendingIntent.getBroadcast(context, sessionId, result, flags);
                session.commit(callback.getIntentSender()); committed = true;
                ready.delete(); ready = null;
            }
        }
    }
    synchronized String cancel() {
        if (!busy()) return "";
        // Android owns a committed install. Its confirmation has its own Cancel button.
        if (committed) return "";
        cancelled = true;
        HttpURLConnection c = connection; if (c != null) c.disconnect();
        if ("permission".equals(phase)) fail(CANCELLED);
        return "";
    }
    synchronized void fail(String why) {
        if (sessionId >= 0) { try { context.getPackageManager().getPackageInstaller().abandonSession(sessionId); } catch (Exception ignored) {} sessionId = -1; }
        if (ready != null) { ready.delete(); ready = null; }
        installedNotice.delete(); phase = CANCELLED.equals(why) ? "cancelled" : "failed"; message = why;
    }
    private String reason(Exception e) {
        String s = e.getMessage();
        // Only known static words enter the UI. Transport exceptions may contain URLs or local paths.
        Set<String> safe = new HashSet<>(Arrays.asList(WIFI, DAMAGED, SIGNER, CANCELLED, NETWORK,
            "The update server sent an address that isn't https. Nothing was changed.",
            "No updates published yet. A new version installs like the first one; your games and settings stay.",
            "There isn't enough space for this update. Nothing was installed.",
            "The download is too slow on this network. Nothing was installed. Try again on a faster Wi-Fi.",
            "This APK isn't the offered pocket-ui update. Nothing was installed.",
            "This update is older than the installed app. Nothing was installed."));
        return safe.contains(s) ? s : "installing".equals(phase) ? "Android couldn't install this update. Nothing was installed." : NETWORK;
    }
    public static final class ResultReceiver extends BroadcastReceiver {
        @Override public void onReceive(Context c, Intent intent) {
            UpdateInstaller u = get(c);
            int requested = intent.getIntExtra("updateSession", -1);
            int actual = intent.getIntExtra(PackageInstaller.EXTRA_SESSION_ID, -1);
            if (requested < 0 || actual != requested) return;
            int status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE);
            // This runs in the app's main process for every view's session: the confirmation opens from here.
            if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
                Intent confirm = intent.getParcelableExtra(Intent.EXTRA_INTENT);
                try { if (confirm == null) throw new IOException(); confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK); c.startActivity(confirm); }
                catch (Exception e) {
                    // Gone, so the view that committed it ends its update (settled()), whichever process it runs in.
                    try { c.getPackageManager().getPackageInstaller().abandonSession(requested); } catch (Exception ignored) {}
                    u.ended(requested, "Android couldn't open the update installer. Nothing was installed.");
                }
            } else if (status == PackageInstaller.STATUS_SUCCESS) {
                u.ended(requested, null);
            } else { u.ended(requested, status == PackageInstaller.STATUS_FAILURE_ABORTED ? CANCELLED : "Android couldn't install this update. Nothing was installed."); }
        }
    }
}
