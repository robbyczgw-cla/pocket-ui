package xyz.pocketui.app;

import android.content.ContentResolver;
import android.content.Context;
import android.content.pm.*;
import java.io.File;
import java.io.IOException;
import java.lang.reflect.Constructor;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.nio.file.Files;

/** The update's key check as a player meets it: a downloaded update signed with the app's own key installs, another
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
        @Override public PackageInstaller getPackageInstaller() { throw new UnsupportedOperationException(); }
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

        System.out.println("UpdateSignerTest: 9 update key cases OK");
    }
}
