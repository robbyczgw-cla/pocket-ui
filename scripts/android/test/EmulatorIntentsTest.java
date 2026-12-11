package xyz.pocketui.app;

import android.content.ClipData;
import android.content.ComponentName;
import android.content.ContentResolver;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageInfo;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.net.Uri;
import java.io.File;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * JVM unit tests for EmulatorIntents (scripts/android/test/java-reader-rule.sh): verifies explicit WatermelonDS
 * launch intents for all three packages, friendly label resolution, preferred variant selection, and URI/grant flags.
 */
public final class EmulatorIntentsTest {
    private static final String ACTIVITY = "me.magnum.melonds.ui.emulator.EmulatorActivity";
    private static final String[] WATERMELON_PACKAGES = {
        "me.magnum.melondualds",
        "me.magnum.melondualds.nightly",
        "me.magnum.melondualds.playstore",
    };

    private static void check(boolean ok, String why) {
        if (!ok) throw new AssertionError(why);
    }

    private static final class FakeContext extends Context {
        private final Set<String> activities = new HashSet<>();
        private final Map<String, String> labels = new HashMap<>();

        FakeContext install(String pkg, String cls, String label) {
            activities.add(pkg + "/" + cls);
            labels.put(pkg, label);
            return this;
        }

        @Override public File getFilesDir() { return new File("."); }
        @Override public ContentResolver getContentResolver() { return null; }
        @Override public Object getSystemService(String name) { return null; }
        @Override public PackageManager getPackageManager() {
            return new PackageManager() {
                @Override public PackageInfo getPackageInfo(String name, int flags) { return null; }
                @Override public PackageInstaller getPackageInstaller() { return null; }
                @Override public ResolveInfo resolveActivity(Intent intent, int flags) {
                    ComponentName c = intent == null ? null : intent.getComponent();
                    if (c == null) return null;
                    return activities.contains(c.getPackageName() + "/" + c.getClassName()) ? new ResolveInfo() : null;
                }
                @Override public ApplicationInfo getApplicationInfo(String packageName, int flags) throws NameNotFoundException {
                    if (!labels.containsKey(packageName)) throw new NameNotFoundException(packageName);
                    ApplicationInfo info = new ApplicationInfo();
                    info.packageName = packageName;
                    return info;
                }
                @Override public CharSequence getApplicationLabel(ApplicationInfo info) {
                    return labels.get(info.packageName);
                }
            };
        }
    }

    public static void main(String[] args) throws Exception {
        watermelondsSinglePackages();
        watermelondsPreferredSelection();
        watermelondsLabelsAndSafLaunch();
        System.out.println("EmulatorIntentsTest ok");
    }

    private static void watermelondsSinglePackages() throws Exception {
        check(!EmulatorIntents.available(new FakeContext(), "nds"), "nds unavailable without WatermelonDS");
        File rom = new File("/storage/emulated/0/ROMs/nds/Mario Kart DS.nds");
        for (String pkg : WATERMELON_PACKAGES) {
            FakeContext ctx = new FakeContext().install(pkg, ACTIVITY, "WatermelonDS");
            check(EmulatorIntents.available(ctx, "nds"), pkg + ": available for nds");

            Intent intent = EmulatorIntents.createForPath(ctx, rom, "nds", "");
            ComponentName comp = intent.getComponent();
            check(comp != null && pkg.equals(comp.getPackageName()), pkg + ": component package");
            check(ACTIVITY.equals(comp.getClassName()), pkg + ": component activity");
            check((pkg + ".LAUNCH_ROM").equals(intent.getAction()), pkg + ": LAUNCH_ROM action, got " + intent.getAction());

            Uri expectedUri = RomProvider.uriOf(ctx, rom);
            check(expectedUri.equals(intent.getData()), pkg + ": RomProvider content URI as data");
            check("application/octet-stream".equals(intent.getType()), pkg + ": octet-stream type");
            ClipData clip = intent.getClipData();
            check(clip != null && clip.getItemCount() == 1 && expectedUri.equals(clip.getItemAt(0).getUri()), pkg + ": ClipData carries ROM URI");

            int flags = intent.getFlags();
            check((flags & Intent.FLAG_GRANT_READ_URI_PERMISSION) != 0, pkg + ": FLAG_GRANT_READ_URI_PERMISSION");
            check((flags & Intent.FLAG_ACTIVITY_CLEAR_TOP) != 0, pkg + ": FLAG_ACTIVITY_CLEAR_TOP");
            check((flags & Intent.FLAG_ACTIVITY_NEW_TASK) != 0, pkg + ": FLAG_ACTIVITY_NEW_TASK");
            check((flags & Intent.FLAG_ACTIVITY_CLEAR_TASK) == 0, pkg + ": must not set CLEAR_TASK (3DS only)");
        }
    }

    private static void watermelondsPreferredSelection() throws Exception {
        FakeContext ctx = new FakeContext()
            .install("me.magnum.melondualds", ACTIVITY, "WatermelonDS")
            .install("me.magnum.melondualds.nightly", ACTIVITY, "melonDS Nightly")
            .install("me.magnum.melondualds.playstore", ACTIVITY, "me.magnum.melondualds.playstore");
        File rom = new File("/storage/emulated/0/ROMs/nds/Chrono Trigger.nds");

        // No preferred package: official GitHub build comes first.
        Intent first = EmulatorIntents.createForPath(ctx, rom, "nds", "");
        check("me.magnum.melondualds".equals(first.getComponent().getPackageName()), "official build first by default");
        check("me.magnum.melondualds.LAUNCH_ROM".equals(first.getAction()), "official action");

        // Preferred nightly and playstore variants are honoured with their own LAUNCH_ROM action.
        for (String pkg : new String[]{"me.magnum.melondualds.nightly", "me.magnum.melondualds.playstore"}) {
            Intent picked = EmulatorIntents.createForPath(ctx, rom, "nds", pkg);
            check(pkg.equals(picked.getComponent().getPackageName()), pkg + ": preferred package");
            check(ACTIVITY.equals(picked.getComponent().getClassName()), pkg + ": preferred activity");
            check((pkg + ".LAUNCH_ROM").equals(picked.getAction()), pkg + ": preferred LAUNCH_ROM action");
        }
    }

    private static void watermelondsLabelsAndSafLaunch() throws Exception {
        FakeContext ctx = new FakeContext()
            .install("me.magnum.melondualds", ACTIVITY, "melonDS")
            .install("me.magnum.melondualds.nightly", ACTIVITY, "melonDualDS")
            .install("me.magnum.melondualds.playstore", ACTIVITY, "me.magnum.melondualds.playstore");
        JSONObject all = new JSONObject(EmulatorIntents.installedApps(ctx, "nds"));
        JSONArray list = all.getJSONArray("nds");
        check(list.length() == 3, "all three WatermelonDS variants listed: " + list);
        for (int i = 0; i < list.length(); i++) {
            JSONObject item = list.getJSONObject(i);
            check(WATERMELON_PACKAGES[i].equals(item.getString("p")), "variant order " + i);
            check("WatermelonDS".equals(item.getString("l")), "friendly label for " + item.getString("p") + ": got " + item.getString("l"));
        }

        Uri safDoc = Uri.parse("content://com.android.externalstorage.documents/tree/primary%3AROMs/document/primary%3AROMs%2Fnds%2FGame.nds");
        Intent saf = EmulatorIntents.create(ctx, safDoc, "nds/Game.nds", "nds", "me.magnum.melondualds.playstore");
        check("me.magnum.melondualds.playstore".equals(saf.getComponent().getPackageName()), "SAF preferred package");
        check(ACTIVITY.equals(saf.getComponent().getClassName()), "SAF activity");
        check("me.magnum.melondualds.playstore.LAUNCH_ROM".equals(saf.getAction()), "SAF LAUNCH_ROM action");
        check(safDoc.equals(saf.getData()), "SAF document URI as data");
        check((saf.getFlags() & Intent.FLAG_GRANT_READ_URI_PERMISSION) != 0, "SAF read grant flag");
        check((saf.getFlags() & Intent.FLAG_GRANT_PREFIX_URI_PERMISSION) != 0, "SAF prefix grant flag");
    }
}
