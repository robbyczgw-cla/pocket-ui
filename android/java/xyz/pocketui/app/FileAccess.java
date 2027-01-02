package xyz.pocketui.app;

/**
 * Whether another app can open a game by its plain path in shared storage (`EmulatorIntents.readsSharedFiles`), from what
 * Android tells about it. Plain Java for the JVM test (scripts/android/test/ExtrasKeysTest.java).
 */
final class FileAccess {
    /** AppOpsManager.MODE_ALLOWED and MODE_DEFAULT (the JVM test has no android.app). */
    static final int ALLOWED = 0, DEFAULT = 3;

    private FileAccess() {}

    /**
     * Before Android 11, after "Don't ask again" Android answers the storage question with no and shows no dialog: it was
     * asked before, and Android wants no reason shown for it either. Then only the app's settings page can allow it.
     */
    static boolean onlyInSettings(boolean askedBefore, boolean rationale) { return askedBefore && !rationale; }

    /**
     * `sdk`: the device's Android; `target`: the app's target SDK; `readGranted`: its storage permission; `allFiles`: its
     * All files access op (AppOpsManager mode, -1 before Android 11); `allFilesGranted`: its MANAGE_EXTERNAL_STORAGE
     * permission, which counts when the op is MODE_DEFAULT (as Environment.isExternalStorageManager reads it). Up to Android
     * 10 (which still honours requestLegacyExternalStorage for any target) and for apps that target 29 or older
     * (29 may have asked for legacy storage, no public API tells) the storage permission reads paths; else only All files
     * access does. Leans to yes: a wrong no blocks a RetroArch that works.
     */
    static boolean readsPaths(int sdk, int target, boolean readGranted, int allFiles, boolean allFilesGranted) {
        boolean legacy = sdk <= 29 || target <= 29;
        return (legacy && readGranted) || allFiles == ALLOWED || (allFiles == DEFAULT && allFilesGranted);
    }

    /**
     * `readsPaths` without its guesses, for a start that would otherwise land on a "no disc" screen: All files access (the op
     * allowed, or at its default with the permission granted), or the storage permission before Android 10 (no scoped
     * storage at all). An Android 10 app on legacy storage counts as no: no public API tells whether it asked for it.
     */
    static boolean readsPathsSurely(int sdk, boolean readGranted, int allFiles, boolean allFilesGranted) {
        return (sdk <= 28 && readGranted) || allFiles == ALLOWED || (allFiles == DEFAULT && allFilesGranted);
    }

    /**
     * What an emulator that takes the game by an extra (NetherSX2's and DuckStation's `bootPath`) gets: the game's real path
     * when it lies in shared storage and the app can read paths there, else our content URI. NetherSX2 boots no disc from a
     * content URI ("Please insert a PlayStation … disc"; RG556, 26.11. and 02.12.2026, the owner's PS2 games), but reads the
     * path with All files access, as ES-DE hands it.
     */
    static String bootValue(String path, String contentUri, boolean readsPaths) {
        boolean shared = path != null && (path.startsWith("/storage/") || path.startsWith("/sdcard/"));
        return shared && readsPaths ? path : contentUri;
    }

    /**
     * The root of the volume that holds one of the app's own folders (Context.getExternalFilesDirs):
     * "/storage/1234-ABCD/Android/data/<pkg>/files" is on "/storage/1234-ABCD". Null for a path that isn't one.
     */
    static String volumeRoot(String filesDir, String pkg) {
        String own = "/Android/data/" + pkg + "/files";
        return filesDir != null && filesDir.endsWith(own) && filesDir.length() > own.length() ? filesDir.substring(0, filesDir.length() - own.length()) : null;
    }

    /**
     * The roots of the mounted removable volumes, each volume once, in this order of trust: the folder Android names
     * (`directories`, StorageVolume.getDirectory, Android 11 and newer; an entry is null where Android names none), the root
     * above the app's own folder on it (`filesDirs`, Android 8 to 10), and "/storage/<uuid>" (`uuids`, the same volumes as
     * `directories` in the same order). A volume is the same one when its root's folder name is.
     */
    static java.util.List<String> removableRoots(java.util.List<String> directories, java.util.List<String> uuids, java.util.List<String> filesDirs, String pkg) {
        java.util.Map<String, String> roots = new java.util.LinkedHashMap<>();
        java.util.List<String> candidates = new java.util.ArrayList<>(directories);
        for (String dir : filesDirs) candidates.add(volumeRoot(dir, pkg));
        for (int i = 0; i < uuids.size(); i++) {
            boolean named = i < directories.size() && directories.get(i) != null;
            String uuid = uuids.get(i);
            if (!named && uuid != null && !uuid.isEmpty() && uuid.indexOf('/') < 0) candidates.add("/storage/" + uuid);
        }
        for (String root : candidates) {
            // One path per line goes to the caller: a path with a line break in it can't.
            if (root == null || !root.startsWith("/") || root.indexOf('\n') >= 0) continue;
            String name = root.substring(root.lastIndexOf('/') + 1).toLowerCase(java.util.Locale.ROOT);
            if (!name.isEmpty() && !roots.containsKey(name)) roots.put(name, root);
        }
        return new java.util.ArrayList<>(roots.values());
    }

    /** DuckStation's package (EmulatorIntents' "psx" profile). */
    static final String DUCKSTATION = "com.github.stenzek.duckstation";

    /** NetherSX2 and its Turnip builds: they boot no disc from our content URI, only from a path (RG556 26.11./02.12.2026). */
    static boolean isNetherSX2(String pkg) {
        return pkg != null && (pkg.equals("xyz.aethersx2.android") || pkg.startsWith("xyz.aethersx2.") || pkg.equals("xyz.nethersx2.android"));
    }

    /**
     * A game file that names other files beside it: a .cue its .bin tracks, a .m3u its discs, a .ccd its .img/.sub, a .mds
     * its .mdf, a .toc or .gdi its tracks. An app opens those by their names in the same folder, which a content URI doesn't have.
     */
    static boolean namesOtherFiles(String path) {
        if (path == null) return false;
        String name = path.substring(path.lastIndexOf('/') + 1).toLowerCase(java.util.Locale.ROOT);
        return name.endsWith(".cue") || name.endsWith(".m3u") || name.endsWith(".ccd") || name.endsWith(".mds") || name.endsWith(".toc") || name.endsWith(".gdi");
    }

    /**
     * Whether the app `pkg` should get the game at `path` by its real path (`bootValue`) instead of our content URI:
     * NetherSX2 for every game; DuckStation for a game of several files (a .cue with its .bin tracks, a .m3u), which it
     * can't put together from a content URI (it looks for the tracks beside the URI's name and finds none). A single-file
     * game (.chd, .pbp, a lone .bin) keeps the URI DuckStation always opened.
     */
    static boolean wantsPath(String pkg, String path) {
        return isNetherSX2(pkg) || (DUCKSTATION.equals(pkg) && namesOtherFiles(path));
    }

    /** WatermelonDS builds (GitHub release, nightly, Play Store). */
    static boolean isWatermelonDS(String pkg) {
        return "me.magnum.melondualds".equals(pkg)
            || "me.magnum.melondualds.nightly".equals(pkg)
            || "me.magnum.melondualds.playstore".equals(pkg);
    }

    /**
     * The app's name as Runs on shows it. NetherSX2 is a patched AetherSX2 and keeps its package and its label "AetherSX2", so
     * players who installed NetherSX2 thought pocket-ui had found the old app instead (Android walk 03.12.2026). WatermelonDS
     * builds may inherit melonDS's label or fall back to their package name. Plain Java for the JVM test.
     */
    static String shownName(String pkg, String label) {
        if (FileAccess.isNetherSX2(pkg) && (label == null || label.isEmpty() || label.equals(pkg) || label.equals("AetherSX2"))) return "NetherSX2 / AetherSX2";
        if (FileAccess.isWatermelonDS(pkg)) {
            if (label == null || label.isEmpty() || label.equals(pkg)) return "WatermelonDS";
            String lower = label.toLowerCase(java.util.Locale.ROOT);
            if (lower.startsWith("melonds") || lower.startsWith("melondualds")) return "WatermelonDS";
        }
        if (label == null || label.isEmpty() || label.equals(pkg)) {
            if ("io.github.gopher64.gopher64".equals(pkg)) return "Gopher64";
            if ("com.joeysretro.joey64".equals(pkg)) return "Joey64";
            if ("org.mupen64plusae.v3.fzurita.pro".equals(pkg)) return "M64Plus FZ Pro";
            if ("org.mupen64plusae.v3.fzurita".equals(pkg) || "org.mupen64plusae.v3.alpha".equals(pkg)) return "M64Plus FZ";
        }
        return label;
    }
}
