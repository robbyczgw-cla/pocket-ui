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
     * `sdk`: the device's Android; `target`: the app's target SDK; `readGranted`: its storage permission; `allFiles`: its
     * All files access op (AppOpsManager mode, -1 before Android 11); `allFilesGranted`: its MANAGE_EXTERNAL_STORAGE
     * permission, which counts when the op is MODE_DEFAULT (as Environment.isExternalStorageManager reads it). Up to Android
     * 10 (which still honours requestLegacyExternalStorage for any target, Sol 29.11.) and for apps that target 29 or older
     * (29 may have asked for legacy storage, no public API tells) the storage permission reads paths; else only All files
     * access does. Leans to yes: a wrong no blocks a RetroArch that works.
     */
    static boolean readsPaths(int sdk, int target, boolean readGranted, int allFiles, boolean allFilesGranted) {
        boolean legacy = sdk <= 29 || target <= 29;
        return (legacy && readGranted) || allFiles == ALLOWED || (allFiles == DEFAULT && allFilesGranted);
    }
}
