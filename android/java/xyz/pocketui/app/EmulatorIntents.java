package xyz.pocketui.app;
import android.content.*;
import android.net.Uri;
import android.provider.DocumentsContract;
import java.io.IOException;

/** Explicit, version-sensitive recipes. Presence is checked before granting or starting anything. */
final class EmulatorIntents {
    private static final String RA_ACTIVITY = "com.retroarch.browser.retroactivity.RetroActivityFuture";
    private static final String MAIN = Intent.ACTION_MAIN, VIEW = Intent.ACTION_VIEW;
    /**
     * The apps that take a profile, in the order they are tried: package, Activity, action, and the extra that carries the
     * document URI (null: the URI is the intent's data). Empty: none can be started from here yet. Checked on the Odin 2 Mini
     * on 10.11.2026 (docs/ANDROID-MVP.md "Emulator recipes"); each goes straight into the game.
     */
    private static String[][] apps(String profile) {
        if (profile.startsWith("retroarch:")) return new String[][]{{"com.retroarch.aarch64", RA_ACTIVITY, MAIN, "ROM"}, {"com.retroarch", RA_ACTIVITY, MAIN, "ROM"}, {"com.retroarch.ra32", RA_ACTIVITY, MAIN, "ROM"}};
        switch (profile) {
            // ARMSX2 2.9.3: Main reads the intent's data (handleExternalLaunchIntent) and goes back to us on Close. The Play Store
            // build is the same app under come.nanodata.armsx2 (2.9.7, same com.armsx2.Main, VIEW with content and file data;
            // RG556 26.11.2026): before this line PS2 fell through to NetherSX2, which said "no disc" for the game.
            // NetherSX2 (xyz.aethersx2.android) stays last: our content URI as bootPath gave "no disc" there (RG556 26.11.).
            // After the builds checked on a device, those ES-DE 3.5 starts the same way (its es_find_rules/es_systems, 29.11.2026;
            // not yet seen on a device here): ARMSX2's nightly (com.armsx2.MainActivity, VIEW with data) and the NetherSX2-Turnip
            // builds (NetherSX2's activity and bootPath).
            // ARMSX2 3.0 (December 2026) names its activity com.armsx2.MainActivity, as the nightly did: each build is tried
            // with both names, the one on the device answers (`chosen`). NetherSX2 also comes as xyz.nethersx2.android with
            // AetherSX2's activity (research 05.12.2026; not yet seen on a device here): before, it was never offered or started.
            case "ps2": return new String[][]{{"com.armsx2", "com.armsx2.Main", VIEW, null},
                {"com.armsx2", "com.armsx2.MainActivity", VIEW, null},
                {"come.nanodata.armsx2", "com.armsx2.Main", VIEW, null},
                {"come.nanodata.armsx2", "com.armsx2.MainActivity", VIEW, null},
                {"com.armsx2.nightly", "com.armsx2.MainActivity", VIEW, null},
                {"xyz.aethersx2.android", "xyz.aethersx2.android.EmulationActivity", MAIN, "bootPath"},
                {"xyz.nethersx2.android", "xyz.aethersx2.android.EmulationActivity", MAIN, "bootPath"},
                {"xyz.aethersx2.tturnip", "xyz.aethersx2.android.EmulationActivity", MAIN, "bootPath"},
                {"xyz.aethersx2.cturnip", "xyz.aethersx2.android.EmulationActivity", MAIN, "bootPath"}};
            // Dolphin 2603a: StartupHandler boots the ClipData's or the data's URI before AutoStartFile.
            case "dolphin": return new String[][]{{"org.dolphinemu.dolphinemu", "org.dolphinemu.dolphinemu.ui.main.MainActivity", MAIN, "AutoStartFile"}};
            case "psx": return new String[][]{{"com.github.stenzek.duckstation", "com.github.stenzek.duckstation.EmulationActivity", MAIN, "bootPath"}};
            case "psp": return new String[][]{{"org.ppsspp.ppsspp", "org.ppsspp.ppsspp.PpssppActivity", VIEW, null}, {"org.ppsspp.ppssppgold", "org.ppsspp.ppsspp.PpssppActivity", VIEW, null}};
            case "3ds": return new String[][]{{"org.azahar_emu.azahar", "org.citra.citra_emu.activities.EmulationActivity", VIEW, null},
                {"io.github.lime3ds.android", "org.citra.citra_emu.activities.EmulationActivity", VIEW, null},
                {"io.github.lime3ds.android", "io.github.lime3ds.android.activities.EmulationActivity", VIEW, null},
                // AzaharPlus: Azahar's activity and VIEW with data, as ES-DE 3.5 starts it (not yet seen on a device here).
                {"io.github.azaharplus.android", "org.citra.citra_emu.activities.EmulationActivity", VIEW, null}};
            // hakuX 1.3.0: LauncherActivity starts the core with the data's URI once a games folder is chosen in it.
            case "xbox": return new String[][]{{"com.rfandango.haku_x", "com.rfandango.haku_x.LauncherActivity", VIEW, null}};
            // Cemu for Android: EmulationActivity with the game as the data, as ES-DE 3.5 starts it (its es_find_rules lists
            // both package names; not yet seen on a device here, Discord #testers 05.12.2026).
            case "wiiu": return new String[][]{{"info.cemu.cemu", "info.cemu.cemu.emulation.EmulationActivity", VIEW, null},
                {"info.cemu.Cemu", "info.cemu.Cemu.emulation.EmulationActivity", VIEW, null}};
            // WatermelonDS: exported EmulatorActivity takes <package>.LAUNCH_ROM with intent.data and read URI permission.
            case "nds": return new String[][]{
                {"me.magnum.melondualds", "me.magnum.melonds.ui.emulator.EmulatorActivity", "me.magnum.melondualds.LAUNCH_ROM", null},
                {"me.magnum.melondualds.nightly", "me.magnum.melonds.ui.emulator.EmulatorActivity", "me.magnum.melondualds.nightly.LAUNCH_ROM", null},
                {"me.magnum.melondualds.playstore", "me.magnum.melonds.ui.emulator.EmulatorActivity", "me.magnum.melondualds.playstore.LAUNCH_ROM", null}};
            // Nintendo 64: Gopher64 (SlintActivity), Joey64 (MainActivity) and M64Plus FZ / Pro / Mupen64Plus AE (SplashActivity) take
            // ACTION_VIEW with a content URI as data and read URI permission; RetroArch keeps mupen64plus_next for existing choices.
            case "n64": return new String[][]{
                {"io.github.gopher64.gopher64", "io.github.gopher64.gopher64.SlintActivity", VIEW, null},
                {"com.joeysretro.joey64", "com.joeysretro.joey64.MainActivity", VIEW, null},
                {"org.mupen64plusae.v3.fzurita.pro", "paulscode.android.mupen64plusae.SplashActivity", VIEW, null},
                {"org.mupen64plusae.v3.fzurita", "paulscode.android.mupen64plusae.SplashActivity", VIEW, null},
                {"org.mupen64plusae.v3.alpha", "paulscode.android.mupen64plusae.SplashActivity", VIEW, null},
                {"com.retroarch.aarch64", RA_ACTIVITY, MAIN, "ROM"},
                {"com.retroarch", RA_ACTIVITY, MAIN, "ROM"},
                {"com.retroarch.ra32", RA_ACTIVITY, MAIN, "ROM"}};
            default: return new String[0][];
        }
    }
    /** The Game check: is an app that takes this profile on the phone? The components `create` would start. */
    static boolean available(Context context, String profile) {
        for (String[] pair : apps(profile)) {
            Intent intent = new Intent(Intent.ACTION_MAIN).setClassName(pair[0], pair[1]);
            if (context.getPackageManager().resolveActivity(intent, 0) != null) return true;
        }
        return false;
    }
    /**
     * Settings → Plays with: for each profile in the comma list, the apps that take it and are on the phone (package and
     * name as the phone shows it), as {"psp":[{"p":"org.ppsspp.ppsspp","l":"PPSSPP"}]}. A profile with none is left out.
     */
    static String installedApps(Context context, String profiles) {
        org.json.JSONObject all = new org.json.JSONObject();
        android.content.pm.PackageManager pm = context.getPackageManager();
        for (String profile : profiles.split(",")) {
            if (profile.isEmpty()) continue;
            org.json.JSONArray found = new org.json.JSONArray();
            java.util.HashSet<String> seen = new java.util.HashSet<>();
            for (String[] app : apps(profile)) {
                if (seen.contains(app[0]) || pm.resolveActivity(new Intent(Intent.ACTION_MAIN).setClassName(app[0], app[1]), 0) == null) continue;
                seen.add(app[0]);
                String name = app[0];
                try { name = String.valueOf(pm.getApplicationLabel(pm.getApplicationInfo(app[0], 0))); } catch (Exception ignored) { }
                name = FileAccess.shownName(app[0], name);
                try { found.put(new org.json.JSONObject().put("p", app[0]).put("l", name)); } catch (org.json.JSONException ignored) { }
            }
            try { if (found.length() > 0) all.put(profile, found); } catch (org.json.JSONException ignored) { }
        }
        return all.toString();
    }
    /** The recipes with the app Settings → Plays with chose first; the others stay behind it, as before. */
    private static String[][] prefer(String[][] candidates, String preferred) {
        if (preferred == null || preferred.isEmpty()) return candidates;
        java.util.ArrayList<String[]> ordered = new java.util.ArrayList<>();
        for (String[] app : candidates) if (app[0].equals(preferred)) ordered.add(app);
        for (String[] app : candidates) if (!app[0].equals(preferred)) ordered.add(app);
        return ordered.toArray(new String[0][]);
    }
    /** Azahar: a game of it starts in a clean task, so closing the game returns to pocket-ui (11.11.2026). Both starts use it. */
    private static void cleanTaskFor(String profile, Intent intent) {
        if (profile.equals("3ds")) intent.addFlags(Intent.FLAG_ACTIVITY_CLEAR_TASK);
    }
    /** RetroArch (64-bit, universal or 32-bit). */
    static boolean isRetroArch(String pkg) {
        return pkg != null && (pkg.equals("com.retroarch") || pkg.startsWith("com.retroarch."));
    }
    /** The RetroArch libretro core for `profile` (`retroarch:<core>`, or `"n64"` -> `mupen64plus_next`). */
    private static String retroArchCore(String profile) throws IOException {
        if (profile.startsWith("retroarch:")) {
            String[] parts = profile.split(":", -1);
            if (parts.length != 2 || !parts[1].matches("[a-z0-9_]+")) throw new IOException("Invalid RetroArch core");
            return parts[1];
        }
        if (profile.equals("n64")) return "mupen64plus_next";
        throw new IOException("No RetroArch core for " + profile);
    }
    private static void populateRetroArch(Context context, Intent intent, String pkg, String core, String rom) throws Exception {
        intent.putExtra("ROM", rom);
        android.content.pm.ApplicationInfo app = context.getPackageManager().getApplicationInfo(pkg, 0);
        String external = android.os.Environment.getExternalStorageDirectory().getAbsolutePath() + "/Android/data/" + pkg + "/files";
        intent.putExtra("LIBRETRO", app.dataDir + "/cores/" + core + "_libretro_android.so");
        // The same defaults RetroArch's own MainMenuActivity supplies. Never override SRAM/state directories.
        intent.putExtra("CONFIGFILE", external + "/retroarch.cfg");
        intent.putExtra("DATADIR", app.dataDir);
        intent.putExtra("APK", app.sourceDir);
        intent.putExtra("SDCARD", android.os.Environment.getExternalStorageDirectory().getAbsolutePath());
        intent.putExtra("EXTERNAL", external);
        intent.putExtra("IME", android.provider.Settings.Secure.getString(context.getContentResolver(), android.provider.Settings.Secure.DEFAULT_INPUT_METHOD));
    }
    static Intent create(Context context, Uri document, String relative, String profile, String preferred) throws Exception {
        if (!"content".equals(document.getScheme()) || !DocumentsContract.isDocumentUri(context, document))
            throw new IOException("A SAF document is required");
        if (profile.startsWith("retroarch:")) retroArchCore(profile);
        Intent intent = new Intent(Intent.ACTION_MAIN);
        String pkg;
        Uri grant = document;
        String[] app = chosen(context, prefer(apps(profile), preferred), intent);
        if (app == null) throw new IOException("No emulator profile for " + profile);
        pkg = app[0];
        if (isRetroArch(pkg)) {
            String core = retroArchCore(profile);
            // RetroArch 1.22.2's VFS uses saf://<escaped tree>/<relative path>, not a content:// ROM path.
            grant = DocumentsContract.buildTreeDocumentUri(document.getAuthority(), DocumentsContract.getTreeDocumentId(document));
            if (relative.startsWith("/") || relative.contains("\\") || java.util.Arrays.asList(relative.split("/")).contains(".."))
                throw new IOException("Invalid relative ROM name");
            String saf = "saf://" + grant.toString().replace("%", "%25").replace("/", "%2F") + "/" + relative;
            populateRetroArch(context, intent, pkg, core, saf);
            // Folder and game names stay out of the log (it goes into problem reports): only that a saf:// path was given.
            android.util.Log.i("PocketMvp", "RetroArch ROM=saf://[path]");
        } else {
            intent.setAction(app[2]);
            if (app[3] == null) intent.setDataAndType(document, "application/octet-stream");
            else intent.putExtra(app[3], document.toString());
        }
        if (context.getPackageManager().resolveActivity(intent, 0) == null)
            throw new IOException("Install and configure the emulator first: " + pkg);
        // Azahar: its own screens (the first-start setup, its game list) stay in the task it was opened in, and the game is
        // pushed on top of them: Close Game then lands on Azahar's list, not here. A clean task ends with the game, and the
        // phone goes back to pocket-ui. Checked on the Odin 2 Mini on 11.11.2026 (Azahar 2126.2, twice, play time counted).
        cleanTaskFor(profile, intent);
        intent.setClipData(ClipData.newRawUri("ROM access", grant));
        intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_PREFIX_URI_PERMISSION | Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_NEW_TASK);
        return intent;
    }
    /**
     * The handheld view's start (android/handheld): the app `preferred` (else the first on the phone) on a game by its real path.
     * RetroArch is given the path itself; the others a read-only content URI of `RomProvider` (nothing is copied), granted with
     * the intent. Same apps, extras and task rules as `create`, which starts a SAF document.
     */
    static Intent createForPath(Context context, java.io.File file, String profile, String preferred) throws Exception {
        if (profile.startsWith("retroarch:")) retroArchCore(profile);
        Intent intent = new Intent(Intent.ACTION_MAIN);
        Uri uri = RomProvider.uriOf(context, file);
        String pkg;
        String[] app = chosen(context, prefer(apps(profile), preferred), intent);
        if (app == null) throw new IOException("No emulator profile for " + profile);
        pkg = app[0];
        if (isRetroArch(pkg)) {
            populateRetroArch(context, intent, pkg, retroArchCore(profile), file.getAbsolutePath());
        } else {
            intent.setAction(app[2]);
            if (app[3] == null) intent.setDataAndType(uri, "application/octet-stream");
            else {
                // The game's own path where the app can read it: NetherSX2 boots no disc from a content URI, DuckStation finds
                // no .bin beside a .cue's URI. Single-file games in DuckStation and Dolphin keep our URI.
                String path = canonical(file);
                String value = FileAccess.wantsPath(pkg, path) ? FileAccess.bootValue(path, uri.toString(), readsSharedFilesSurely(context, pkg)) : uri.toString();
                intent.putExtra(app[3], value);
                android.util.Log.i("PocketMvp", "launch " + pkg + " " + app[3] + "=" + (value.startsWith("content:") ? "content URI" : "path"));
            }
        }
        if (context.getPackageManager().resolveActivity(intent, 0) == null)
            throw new IOException("Install and configure the emulator first: " + pkg);
        cleanTaskFor(profile, intent);
        intent.setClipData(ClipData.newRawUri("ROM access", uri));
        intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_NEW_TASK);
        return intent;
    }
    /**
     * Whether `pkg` can open a game by its plain path in shared storage, as `createForPath` hands it to RetroArch. RetroArch
     * from the Google Play Store uses Android's Storage Access Framework since 2026 (ES-DE 3.5.0's changelog: its own "SAF
     * mode"), so a path given to it opens nothing and the player looked at a black screen. Legacy storage (target SDK 29 or
     * older) with the storage permission granted, or All files access, reads it.
     * True whenever Android doesn't say (the start goes on as before); false only when it clearly can't.
     */
    static boolean readsSharedFiles(Context context, String pkg) {
        Boolean reads = readsShared(context, pkg);
        return reads == null || reads;
    }
    private static String canonical(java.io.File file) {
        try { return file.getCanonicalPath(); } catch (IOException e) { return file.getAbsolutePath(); }
    }
    /**
     * Why the app would get our content URI for `file` although it needs the path (`FileAccess.wantsPath`: no sure path
     * access, or a game outside shared storage), as `appStartFailed`'s word: "nethersx2" (no disc), "duckstation" (a .cue
     * or .m3u without its other files). Null: the start goes on.
     */
    static String pathAppWouldGetUri(Context context, String pkg, java.io.File file) {
        String path = canonical(file);
        if (!FileAccess.wantsPath(pkg, path)) return null;
        if (!FileAccess.bootValue(path, "content:", readsSharedFilesSurely(context, pkg)).equals("content:")) return null;
        return FileAccess.isNetherSX2(pkg) ? "nethersx2" : "duckstation";
    }
    /** `readsSharedFiles`, but no when Android doesn't say: a path the app can't open is a game that never arrives. */
    static boolean readsSharedFilesSurely(Context context, String pkg) {
        // Android 10 has no All files access; legacy storage can't be read from outside, so its guess decides there.
        if (android.os.Build.VERSION.SDK_INT == 29) return readsSharedFiles(context, pkg);
        try {
            android.content.pm.PackageManager pm = context.getPackageManager();
            android.content.pm.ApplicationInfo app = pm.getApplicationInfo(pkg, 0);
            boolean read = pm.checkPermission(android.Manifest.permission.READ_EXTERNAL_STORAGE, pkg) == android.content.pm.PackageManager.PERMISSION_GRANTED;
            android.app.AppOpsManager ops = (android.app.AppOpsManager) context.getSystemService(Context.APP_OPS_SERVICE);
            int all = ops != null && android.os.Build.VERSION.SDK_INT >= 30 ? ops.unsafeCheckOpNoThrow("android:manage_external_storage", app.uid, pkg) : -1;
            boolean manage = android.os.Build.VERSION.SDK_INT >= 30 && pm.checkPermission("android.permission.MANAGE_EXTERNAL_STORAGE", pkg) == android.content.pm.PackageManager.PERMISSION_GRANTED;
            return FileAccess.readsPathsSurely(android.os.Build.VERSION.SDK_INT, read, all, manage);
        } catch (Exception e) {
            android.util.Log.w("PocketMvp", "readsSharedFilesSurely " + pkg + ": " + e);
            return false;
        }
    }
    private static Boolean readsShared(Context context, String pkg) {
        try {
            android.content.pm.PackageManager pm = context.getPackageManager();
            android.content.pm.ApplicationInfo app = pm.getApplicationInfo(pkg, 0);
            boolean read = pm.checkPermission(android.Manifest.permission.READ_EXTERNAL_STORAGE, pkg) == android.content.pm.PackageManager.PERMISSION_GRANTED;
            android.app.AppOpsManager ops = (android.app.AppOpsManager) context.getSystemService(Context.APP_OPS_SERVICE);
            if (ops == null) return null;
            int all = android.os.Build.VERSION.SDK_INT >= 30 ? ops.unsafeCheckOpNoThrow("android:manage_external_storage", app.uid, pkg) : -1;
            boolean manage = android.os.Build.VERSION.SDK_INT >= 30 && pm.checkPermission("android.permission.MANAGE_EXTERNAL_STORAGE", pkg) == android.content.pm.PackageManager.PERMISSION_GRANTED;
            return FileAccess.readsPaths(android.os.Build.VERSION.SDK_INT, app.targetSdkVersion, read, all, manage);
        } catch (Exception e) {
            android.util.Log.w("PocketMvp", "readsSharedFiles " + pkg + ": " + e);
            return null;
        }
    }
    /** The first candidate on the phone, its component set on `intent`. Null: the profile has none. */
    private static String[] chosen(Context context, String[][] candidates, Intent intent) throws IOException {
        if (candidates.length == 0) return null;
        for (String[] app : candidates) {
            intent.setClassName(app[0], app[1]);
            if (context.getPackageManager().resolveActivity(intent, 0) != null) return app;
        }
        throw new IOException("No compatible emulator installed (" + candidates[0][0] + ")");
    }
}
