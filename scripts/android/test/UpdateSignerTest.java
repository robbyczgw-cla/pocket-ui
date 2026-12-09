package xyz.pocketui.app;

import android.app.Activity;
import android.content.ContentResolver;
import android.content.Context;
import android.content.pm.*;
import java.io.File;
import java.io.IOException;
import java.lang.reflect.Constructor;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.nio.file.Files;

/** The update as a player meets it. Cancel and leftovers: a cancel while the download is checked ends the update
 *  instead of opening Android's permission page, a late step of a cancelled update never touches the next one, and an
 *  APK left behind by a closed app is removed on the next start. The key check: a downloaded update signed with the app's own key installs, another
 *  key is refused, and when Android can't show the certificates the update goes on to Android's installer (which checks
 *  the key itself) instead of a wrong "different signing key". The package manager here answers like Android 9 to 13
 *  do for an APK file: certificates only when GET_SIGNATURES is asked for. */
public final class UpdateSignerTest {
    static final String PKG = "xyz.pocketui.fixture";
    static final byte[] KEY = {1, 2, 3, 4}, OTHER = {9, 8, 7, 6}, NEW_KEY = {5, 5, 5, 5};

    /** What Android returns for the APK file, or null; certificates only for GET_SIGNATURES. */
    static final class Archive {
        String pkg = PKG, name = "2.0.0-android.1"; int code = 2000001;
        Signature[] contents = {new Signature(KEY)}, history = {new Signature(KEY)};
        boolean noCertificates, missing;
    }

    static final class Pm extends PackageManager {
        final Archive archive; final Signature[] installed;
        Pm(Archive archive, Signature[] installed) { this.archive = archive; this.installed = installed; }
        @Override public PackageInfo getPackageInfo(String name, int flags) {
            PackageInfo p = new PackageInfo();
            p.packageName = name; p.versionName = "1.0.0-android.1"; p.versionCode = 1000001;
            p.signatures = installed; p.signingInfo = new SigningInfo(installed, installed, installed.length > 1);
            return p;
        }
        @Override public PackageInfo getPackageArchiveInfo(String path, int flags) {
            if (archive.missing) return null;
            PackageInfo p = new PackageInfo();
            p.packageName = archive.pkg; p.versionName = archive.name; p.versionCode = archive.code;
            if ((flags & GET_SIGNATURES) != 0 && !archive.noCertificates) {
                p.signatures = new Signature[]{archive.history[0]};
                p.signingInfo = new SigningInfo(archive.contents, archive.history, archive.contents.length > 1);
            }
            return p;
        }
        boolean installerUsed; PackageInstaller installer;
        @Override public PackageInstaller getPackageInstaller() {
            if (installer != null) return installer;
            installerUsed = true; throw new IllegalStateException("installer used");
        }
    }

    static final class Act extends Activity {
        final File dir; final PackageManager pm;
        Act(File dir, PackageManager pm) { this.dir = dir; this.pm = pm; }
        @Override public File getFilesDir() { return dir; }
        @Override public ContentResolver getContentResolver() { throw new UnsupportedOperationException(); }
        @Override public PackageManager getPackageManager() { return pm; }
        @Override public Object getSystemService(String name) { return null; }
        @Override public void startActivityForResult(android.content.Intent i, int request) { throw new AssertionError("permission page opened"); }
    }

    static UpdateInstaller fresh(Context c) throws Exception {
        Constructor<UpdateInstaller> make = UpdateInstaller.class.getDeclaredConstructor(Context.class);
        make.setAccessible(true);
        return make.newInstance(c);
    }
    static void set(Object o, String name, Object value) throws Exception {
        java.lang.reflect.Field f = UpdateInstaller.class.getDeclaredField(name); f.setAccessible(true); f.set(o, value);
    }
    static String phase(UpdateInstaller u) throws Exception { return new org.json.JSONObject(u.status()).getString("phase"); }

    /** Leftovers, a cancel while checking, and a late worker of a cancelled update. */
    static void cancelAndLeftovers() throws Exception {
        File dir = Files.createTempDirectory("update-cancel").toFile();
        File part = new File(dir, "pocket-update.apk.part"), apk = new File(dir, "pocket-update.apk"), notice = new File(dir, "pocket-update-version");
        File otherView = new File(dir, "pocket-update-999999999.apk");
        for (File f : new File[]{part, apk, notice, otherView}) Files.write(f.toPath(), new byte[]{1});
        Pm pm = new Pm(new Archive(), new Signature[]{new Signature(KEY)});
        Act a = new Act(dir, pm);
        UpdateInstaller u = fresh(a);
        if (part.exists() || apk.exists() || otherView.exists()) throw new AssertionError("an APK left by a closed app still takes space");
        if (!notice.exists()) throw new AssertionError("the \"updated\" notice was removed");

        // Cancel pressed while the download is checked: the permission page never opens, the update ends as cancelled.
        set(u, "attempt", 1); set(u, "phase", "checking"); set(u, "cancelled", true);
        Method ask = UpdateInstaller.class.getDeclaredMethod("askPermission", Activity.class, int.class); ask.setAccessible(true);
        try { ask.invoke(u, a, 1); throw new AssertionError("permission asked after a cancel"); }
        catch (InvocationTargetException e) { if (!(e.getCause() instanceof IOException)) throw e; }
        if ("permission".equals(phase(u))) throw new AssertionError("a cancelled update waits on the permission page");

        // A late worker of a cancelled update (attempt 1) while the next one (attempt 2) downloads: it neither hands the
        // new, unchecked file to Android nor ends the new update.
        File next = new File(dir, "next.apk.part"); Files.write(next.toPath(), new byte[]{2});
        set(u, "attempt", 2); set(u, "cancelled", false); set(u, "phase", "downloading"); set(u, "ready", next);
        Method install = UpdateInstaller.class.getDeclaredMethod("install", Activity.class, int.class); install.setAccessible(true);
        try { install.invoke(u, a, 1); } catch (InvocationTargetException e) { if (!(e.getCause() instanceof IOException)) throw e; }
        if (pm.installerUsed) throw new AssertionError("a cancelled update's worker handed the next download to Android");
        Method failFor = UpdateInstaller.class.getDeclaredMethod("failFor", int.class, String.class); failFor.setAccessible(true);
        failFor.invoke(u, 1, "Cancelled. Nothing was installed.");
        if (!"downloading".equals(phase(u)) || !next.exists()) throw new AssertionError("a cancelled update's worker ended the next one");

        // The other view (its own process, still running: pid 1 here) waits on Android's permission page with a checked
        // APK: a view starting now leaves that APK where it is.
        File live = new File(dir, "pocket-update-1.apk"); Files.write(live.toPath(), new byte[]{3});
        fresh(a);
        if (!live.exists()) throw new AssertionError("a starting view deleted the APK another view is installing");

        // Android's confirmation cancelled in the handheld view: Android tells the app's main process, not this one.
        // Once the session is gone the update ends (Cancel and a retry work again) and the "updated" notice stays.
        UpdateInstaller h = fresh(a);
        final boolean[] gone = {false};
        pm.installer = new PackageInstaller() {
            @Override public int createSession(SessionParams params) { throw new IllegalStateException(); }
            @Override public Session openSession(int id) { throw new IllegalStateException(); }
            @Override public void abandonSession(int id) {}
            @Override public SessionInfo getSessionInfo(int id) { return gone[0] ? null : new SessionInfo(); }
        };
        Files.write(notice.toPath(), "2.0.0-android.1".getBytes("UTF-8"));
        set(h, "phase", "installing"); set(h, "committed", true); set(h, "sessionId", 7);
        if (!"installing".equals(phase(h))) throw new AssertionError("an install Android still shows ended early");
        gone[0] = true;
        if (!"cancelled".equals(phase(h)) || h.busy()) throw new AssertionError("the handheld view stays busy after Android's confirmation was cancelled");
        if (!notice.exists()) throw new AssertionError("the \"updated\" notice was removed");

        // Android's late word on that cancelled session (or on the other view's) arrives while a new try downloads.
        File retry = new File(dir, "retry.apk.part"); Files.write(retry.toPath(), new byte[]{4});
        set(h, "phase", "downloading"); set(h, "committed", false); set(h, "ready", retry);
        h.ended(7, "Cancelled. Nothing was installed.");
        if (!"downloading".equals(phase(h)) || !retry.exists()) throw new AssertionError("a late result of an earlier install ended the new try");
        set(h, "sessionId", 9); h.ended(7, "Cancelled. Nothing was installed.");
        if (!"downloading".equals(phase(h)) || !retry.exists()) throw new AssertionError("another session's result ended this install");
        h.ended(9, "Cancelled. Nothing was installed.");
        if (!"cancelled".equals(phase(h))) throw new AssertionError("this session's own result was ignored");
        for (File f : dir.listFiles()) f.delete();
        dir.delete();
    }

    static final class Ctx extends Context {
        final File dir; final PackageManager pm;
        Ctx(File dir, PackageManager pm) { this.dir = dir; this.pm = pm; }
        @Override public File getFilesDir() { return dir; }
        @Override public ContentResolver getContentResolver() { throw new UnsupportedOperationException(); }
        @Override public PackageManager getPackageManager() { return pm; }
        @Override public Object getSystemService(String name) { return null; }
    }

    /** "" when the update goes on to Android's installer, else the message the player reads. */
    static String check(Archive archive, Signature... installed) throws Exception {
        File dir = Files.createTempDirectory("update-signer").toFile();
        File apk = new File(dir, "pocket-update.apk");
        Files.write(apk.toPath(), new byte[]{0});
        try {
            Constructor<UpdateInstaller> make = UpdateInstaller.class.getDeclaredConstructor(Context.class);
            make.setAccessible(true);
            UpdateInstaller u = make.newInstance(new Ctx(dir, new Pm(archive, installed)));
            Method validate = UpdateInstaller.class.getDeclaredMethod("validate", File.class, String.class);
            validate.setAccessible(true);
            try { validate.invoke(u, apk, "2.0.0-android.1"); return ""; }
            catch (InvocationTargetException e) { if (e.getCause() instanceof IOException) return e.getCause().getMessage(); throw e; }
        } finally { apk.delete(); new File(dir, "pocket-update-version").delete(); dir.delete(); }
    }

    static void expect(String what, String got, String want) {
        if (!got.equals(want)) throw new AssertionError(what + ": expected \"" + want + "\", got \"" + got + "\"");
    }

    public static void main(String[] args) throws Exception {
        String installs = "", signer = "This APK has a different signing key. Nothing was installed.";
        Signature own = new Signature(KEY);

        expect("same key (Android 13's APK parser)", check(new Archive(), own), installs);

        Archive other = new Archive(); other.contents = other.history = new Signature[]{new Signature(OTHER)};
        expect("another key", check(other, own), signer);

        Archive blind = new Archive(); blind.noCertificates = true;
        expect("no certificates from Android", check(blind, own), installs);

        Archive unread = new Archive(); unread.missing = true;
        expect("APK details unreadable", check(unread, own), installs);

        Archive rotated = new Archive(); rotated.contents = new Signature[]{new Signature(NEW_KEY)};
        rotated.history = new Signature[]{new Signature(KEY), new Signature(NEW_KEY)};
        expect("new key whose proof names the installed key", check(rotated, own), installs);

        Archive two = new Archive(); two.contents = two.history = new Signature[]{new Signature(OTHER), new Signature(KEY)};
        expect("same two signers in another order", check(two, new Signature(KEY), new Signature(OTHER)), installs);
        expect("one of two signers missing", check(two, own), signer);

        Archive foreign = new Archive(); foreign.pkg = "com.example.other";
        expect("another app", check(foreign, own), "This APK isn't the offered pocket-ui update. Nothing was installed.");

        Archive older = new Archive(); older.code = 1000001;
        expect("not newer", check(older, own), "This update is older than the installed app. Nothing was installed.");

        cancelAndLeftovers();
        System.out.println("UpdateSignerTest: 9 update key cases, cancel and leftovers OK");
    }
}
