package xyz.pocketui.app;

import android.content.ActivityNotFoundException;
import android.content.ContentResolver;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.database.Cursor;
import android.net.Uri;
import java.io.File;
import java.lang.reflect.Proxy;
import java.nio.file.Files;
import java.util.HashMap;
import java.util.Map;

/**
 * Android's folder picker as the view uses it: whatever ends without games leaves a word for the page
 * (PocketBase.folderTrouble, listingTrouble), once. The app's own PocketBase, with a device without a picker, a player who goes back, a
 * folder without a lasting grant and a provider with a very large folder. Run by scripts/android/test/launch-attempts.sh.
 */
public final class FolderPickTest {
    private static final String TREE = "content://provider/tree/roms";

    private static void check(boolean ok, String why) {
        if (!ok) throw new AssertionError(why);
    }

    private static final class View extends PocketBase {
        final File files;
        final Map<String, Object> kept = new HashMap<>();
        RuntimeException refuses;
        int request = -1, entries;
        boolean grants = true;

        View(File files) { this.files = files; }

        @Override public void startActivityForResult(Intent intent, int request) {
            if (refuses != null) throw refuses;
            this.request = request;
        }
        @Override public SharedPreferences getSharedPreferences(String name, int mode) {
            SharedPreferences.Editor[] edit = new SharedPreferences.Editor[1];
            edit[0] = (SharedPreferences.Editor) Proxy.newProxyInstance(getClass().getClassLoader(), new Class<?>[] {SharedPreferences.Editor.class}, (p, m, a) -> {
                if (m.getName().equals("commit")) return true;
                kept.put((String) a[0], a[1]);
                return edit[0];
            });
            return (SharedPreferences) Proxy.newProxyInstance(getClass().getClassLoader(), new Class<?>[] {SharedPreferences.class}, (p, m, a) ->
                m.getName().equals("edit") ? edit[0] : kept.getOrDefault((String) a[0], a[1]));
        }
        private final ContentResolver provider = new ContentResolver() {
            @Override public java.io.InputStream openInputStream(Uri u) { return null; }
            @Override public android.os.ParcelFileDescriptor openFileDescriptor(Uri u, String mode) { return null; }
            @Override public void takePersistableUriPermission(Uri u, int flags) { if (!grants) throw new SecurityException("no persistable grant"); }
            @Override public Cursor query(Uri u, String[] fields, String a, String[] b, String c) {
                return new Cursor() {
                    private int at;
                    @Override public boolean moveToFirst() { return false; }
                    @Override public boolean moveToNext() { return at++ < entries; }
                    @Override public boolean isNull(int i) { return true; }
                    @Override public long getLong(int i) { return 0; }
                    @Override public String getString(int i) { return i == 2 ? "application/octet-stream" : "game" + at + ".gba"; }
                    @Override public void close() { }
                };
            }
        };
        @Override public ContentResolver getContentResolver() { return provider; }
        @Override public Object getSystemService(String name) { return null; }
        @Override public PackageManager getPackageManager() { return null; }
        @Override public File getFilesDir() { return files; }
        @Override protected boolean dialogs() { return false; }
        @Override protected boolean nativeBack() { return false; }
        @Override protected void nativeConfigurationChanged() { }
        @Override protected void nativePadGone() { }
        @Override protected String nativePrepareDocument(int fd, String key, String name) { return ""; }
        @Override protected boolean nativeLaunchWanted(long n, boolean taking) { return false; }
        @Override protected void nativeLaunchTaken(long n, boolean handed, String why) { }

        void answers(int result, Intent data) { onActivityResult(request, result, data); }
        void says(String word, String when) {
            String is = folderTrouble();
            check(is.equals(word), when + ": \"" + word + "\", not \"" + is + "\"");
            check(folderTrouble().isEmpty(), when + ": said once");
        }
    }

    private static Intent folder(int flags) { return new Intent(Intent.ACTION_VIEW, Uri.parse(TREE)).addFlags(flags); }

    public static void main(String[] args) throws Exception {
        View v = new View(Files.createTempDirectory("folder-pick").toFile());
        int ok = -1, back = 0;

        v.chooseFolderAt("");
        v.says("", "the picker is open");
        v.answers(back, null);
        v.says("cancelled", "the player went back");

        v.chooseFolderAt("");
        v.answers(ok, new Intent());
        v.says("refused", "no folder in the answer");
        v.chooseFolderAt("");
        v.answers(ok, folder(0));
        v.says("refused", "no right to read");
        v.grants = false;
        v.chooseFolderAt("");
        v.answers(ok, folder(Intent.FLAG_GRANT_READ_URI_PERMISSION));
        v.says("refused", "no lasting grant");
        check(v.selectedRoots().equals("[]"), "none of them is a games folder: " + v.selectedRoots());

        for (RuntimeException none : new RuntimeException[] {new ActivityNotFoundException(), new SecurityException("not for you")}) {
            v.refuses = none;
            v.chooseFolderAt("");
            v.says("no-picker", none.getClass().getSimpleName());
        }
        v.refuses = null;

        // A word nobody read is no word about the next folder.
        v.chooseFolderAt("");
        v.answers(back, null);
        v.chooseFolderAt("");
        v.grants = true;
        v.answers(ok, folder(Intent.FLAG_GRANT_READ_URI_PERMISSION));
        v.says("", "a folder picked");
        check(v.selectedRoots().contains("provider"), "it is a games folder now: " + v.selectedRoots());

        v.entries = PocketBase.MAX_ENTRIES;
        v.scanLibrary(TREE);
        check(v.listingTrouble().isEmpty(), "as many as a listing takes");
        v.entries++;
        try { v.scanLibrary(TREE); throw new AssertionError("a listing without an end"); }
        catch (java.io.IOException e) { check(v.listingTrouble().equals("big"), "one more: " + e.getMessage()); }
        v.says("", "the listing's word is its own");
        v.entries = 1;
        v.scanLibrary(TREE);
        check(v.listingTrouble().isEmpty(), "the next listing is a new one");
        System.out.println("FolderPickTest ok");
    }
}
