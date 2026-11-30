package xyz.pocketui.app;

/**
 * The kept answer of Settings' "Check root" (`Extras.root`, file extras/root) after a later `su` call. Plain Java for the JVM
 * test (scripts/android/test/ExtrasKeysTest.java).
 *
 * Sol's review of the extras (0.8.1): a "yes" outlived root itself. With Magisk removed, `su` is no program any more, yet
 * the pause menu still offered Save state and Load state and every press went nowhere. A `su` that could not start at all
 * (null from `Extras.su`) now forgets the "yes": the row asks again ("" = not asked). A refusal or a failing command keeps
 * it: that says nothing about root being gone.
 */
final class RootMark {
    private RootMark() {}

    static String after(String kept, String suOut) {
        return suOut == null && "yes".equals(kept == null ? "" : kept.trim()) ? "" : kept;
    }
}
