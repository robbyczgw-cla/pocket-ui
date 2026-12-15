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
 * and N64 (Gopher64, Joey64, M64Plus FZ / Pro / Alpha, RetroArch compatibility) launch intents, friendly label
 * resolution, preferred variant selection, and URI/grant flags.
 */
public final class EmulatorIntentsTest {
    private static final String ACTIVITY = "me.magnum.melonds.ui.emulator.EmulatorActivity";
    private static final String RA_ACTIVITY = "com.retroarch.browser.retroactivity.RetroActivityFuture";
    private static final String[] WATERMELON_PACKAGES = {
        "me.magnum.melondualds",
        "me.magnum.melondualds.nightly",
        "me.magnum.melondualds.playstore",
    };
    private static final String[][] N64_STANDALONE = {
        {"io.github.gopher64.gopher64", "io.github.gopher64.gopher64.SlintActivity", "Gopher64"},
        {"com.joeysretro.joey64", "com.joeysretro.joey64.MainActivity", "Joey64"},
        {"org.mupen64plusae.v3.fzurita.pro", "paulscode.android.mupen64plusae.SplashActivity", "M64Plus FZ Pro"},
        {"org.mupen64plusae.v3.fzurita", "paulscode.android.mupen64plusae.SplashActivity", "M64Plus FZ"},
        {"org.mupen64plusae.v3.alpha", "paulscode.android.mupen64plusae.SplashActivity", "M64Plus FZ"},
    };
    private static final String[] RETROARCH_PACKAGES = {
        "com.retroarch.aarch64",
        "com.retroarch",
        "com.retroarch.ra32",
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
                    info.dataDir = "/data/user/0/" + packageName;
                    info.sourceDir = "/data/app/" + packageName + "/base.apk";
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
        n64SinglePackages();
        n64PreferredSelectionAndLabels();
        n64RetroArchCompatibility();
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

    private static void n64SinglePackages() throws Exception {
        check(!EmulatorIntents.available(new FakeContext(), "n64"), "n64 unavailable without an N64 app");
        File rom = new File("/storage/emulated/0/ROMs/n64/Super Mario 64.z64");
        Uri safDoc = Uri.parse("content://com.android.externalstorage.documents/tree/primary%3AROMs/document/primary%3AROMs%2Fn64%2FSuper%20Mario%2064.z64");
        for (String[] entry : N64_STANDALONE) {
            String pkg = entry[0], cls = entry[1], expectedLabel = entry[2];
            check(!EmulatorIntents.isRetroArch(pkg), pkg + ": not RetroArch");
            FakeContext ctx = new FakeContext().install(pkg, cls, expectedLabel);
            check(EmulatorIntents.available(ctx, "n64"), pkg + ": available for n64");

            Intent intent = EmulatorIntents.createForPath(ctx, rom, "n64", "");
            ComponentName comp = intent.getComponent();
            check(comp != null && pkg.equals(comp.getPackageName()), pkg + ": component package");
            check(cls.equals(comp.getClassName()), pkg + ": component activity, got " + comp.getClassName());
            check(Intent.ACTION_VIEW.equals(intent.getAction()), pkg + ": ACTION_VIEW, got " + intent.getAction());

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

            Intent saf = EmulatorIntents.create(ctx, safDoc, "n64/Super Mario 64.z64", "n64", pkg);
            check(pkg.equals(saf.getComponent().getPackageName()), pkg + ": SAF package");
            check(cls.equals(saf.getComponent().getClassName()), pkg + ": SAF activity");
            check(Intent.ACTION_VIEW.equals(saf.getAction()), pkg + ": SAF ACTION_VIEW");
            check(safDoc.equals(saf.getData()), pkg + ": SAF URI as data");
            check((saf.getFlags() & Intent.FLAG_GRANT_READ_URI_PERMISSION) != 0, pkg + ": SAF read grant");
            check((saf.getFlags() & Intent.FLAG_GRANT_PREFIX_URI_PERMISSION) != 0, pkg + ": SAF prefix grant");
        }
    }

    private static void n64PreferredSelectionAndLabels() throws Exception {
        FakeContext ctx = new FakeContext();
        // Raw package names verify FileAccess.shownName fallback for every N64 launcher.
        for (String[] entry : N64_STANDALONE) ctx.install(entry[0], entry[1], entry[0]);
        ctx.install("com.retroarch.aarch64", RA_ACTIVITY, "RetroArch");

        JSONObject all = new JSONObject(EmulatorIntents.installedApps(ctx, "n64"));
        JSONArray list = all.getJSONArray("n64");
        check(list.length() == N64_STANDALONE.length + 1, "all five standalone N64 apps plus RetroArch listed: " + list);
        for (int i = 0; i < N64_STANDALONE.length; i++) {
            JSONObject item = list.getJSONObject(i);
            check(N64_STANDALONE[i][0].equals(item.getString("p")), "N64 app order " + i);
            check(N64_STANDALONE[i][2].equals(item.getString("l")), "friendly label for " + item.getString("p") + ": got " + item.getString("l"));
        }
        check("com.retroarch.aarch64".equals(list.getJSONObject(N64_STANDALONE.length).getString("p")), "RetroArch listed after standalone N64 apps");
        check("RetroArch".equals(list.getJSONObject(N64_STANDALONE.length).getString("l")), "RetroArch label");

        File rom = new File("/storage/emulated/0/ROMs/n64/Star Fox 64.z64");
        // Default order without preferred package picks Gopher64 first.
        Intent first = EmulatorIntents.createForPath(ctx, rom, "n64", "");
        check("io.github.gopher64.gopher64".equals(first.getComponent().getPackageName()), "Gopher64 first by default");
        check("io.github.gopher64.gopher64.SlintActivity".equals(first.getComponent().getClassName()), "Gopher64 SlintActivity");

        // Each standalone N64 launcher can be explicitly preferred.
        for (String[] entry : N64_STANDALONE) {
            Intent picked = EmulatorIntents.createForPath(ctx, rom, "n64", entry[0]);
            check(entry[0].equals(picked.getComponent().getPackageName()), entry[0] + ": preferred package");
            check(entry[1].equals(picked.getComponent().getClassName()), entry[0] + ": preferred activity");
            check(Intent.ACTION_VIEW.equals(picked.getAction()), entry[0] + ": preferred ACTION_VIEW");
        }
    }

    private static void n64RetroArchCompatibility() throws Exception {
        File rom = new File("/storage/emulated/0/ROMs/n64/Paper Mario.z64");
        Uri safDoc = Uri.parse("content://com.android.externalstorage.documents/tree/primary%3AROMs/document/primary%3AROMs%2Fn64%2FPaper%20Mario.z64");
        for (String raPkg : RETROARCH_PACKAGES) {
            check(EmulatorIntents.isRetroArch(raPkg), raPkg + ": recognised as RetroArch");
            FakeContext ctx = new FakeContext()
                .install("io.github.gopher64.gopher64", "io.github.gopher64.gopher64.SlintActivity", "Gopher64")
                .install(raPkg, RA_ACTIVITY, "RetroArch");

            // Existing RetroArch choice under the new "n64" profile still launches mupen64plus_next in RetroArch.
            Intent byPath = EmulatorIntents.createForPath(ctx, rom, "n64", raPkg);
            check(raPkg.equals(byPath.getComponent().getPackageName()), raPkg + ": RetroArch package");
            check(RA_ACTIVITY.equals(byPath.getComponent().getClassName()), raPkg + ": RetroArch activity");
            check(Intent.ACTION_MAIN.equals(byPath.getAction()), raPkg + ": RetroArch uses ACTION_MAIN");
            check(byPath.getData() == null, raPkg + ": RetroArch takes ROM extra, not data URI");
            check(rom.getAbsolutePath().equals(byPath.getStringExtra("ROM")), raPkg + ": ROM path extra");
            check(("/data/user/0/" + raPkg + "/cores/mupen64plus_next_libretro_android.so").equals(byPath.getStringExtra("LIBRETRO")), raPkg + ": mupen64plus_next core");

            Intent bySaf = EmulatorIntents.create(ctx, safDoc, "n64/Paper Mario.z64", "n64", raPkg);
            check(raPkg.equals(bySaf.getComponent().getPackageName()), raPkg + ": SAF RetroArch package");
            check(Intent.ACTION_MAIN.equals(bySaf.getAction()), raPkg + ": SAF RetroArch ACTION_MAIN");
            String safRom = bySaf.getStringExtra("ROM");
            check(safRom != null && safRom.startsWith("saf://") && safRom.endsWith("/n64/Paper Mario.z64"), raPkg + ": SAF ROM extra, got " + safRom);
            check(("/data/user/0/" + raPkg + "/cores/mupen64plus_next_libretro_android.so").equals(bySaf.getStringExtra("LIBRETRO")), raPkg + ": SAF LIBRETRO");
        }

        // Invalid retroarch: core names stay rejected before resolving packages.
        try {
            EmulatorIntents.createForPath(new FakeContext(), rom, "retroarch:bad-core!", "");
            check(false, "invalid RetroArch core must throw");
        } catch (java.io.IOException expected) {
            check(String.valueOf(expected.getMessage()).contains("Invalid RetroArch core"), "unexpected message: " + expected.getMessage());
        }
    }
}
