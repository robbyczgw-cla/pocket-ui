package xyz.pocketui.app;

/**
 * "Play" on the game that still runs in another emulator app (after the pause menu's "Back to the shelf"): its task comes to
 * the front instead of a new start over it. Plain Java for the JVM test (scripts/android/test/ExtrasKeysTest.java).
 *
 * Dolphin 2609a (Mini V2, Android 13, 29.11.2026): its MainActivity hands the game to EmulationActivity and finishes, so the
 * running game is its task's root. The second start with FLAG_ACTIVITY_CLEAR_TOP found no MainActivity to clear and put a new
 * one, Dolphin's game list, over the running game (Dolphin ignores a start while a game runs). The same intent without
 * CLEAR_TOP is the task's own intent, and Android brings the task to the front ("Activity not started, its current task has
 * been brought to the front"). Without a task the same start boots the game anew; a task that holds Dolphin's list instead
 * (its process ended, or the game was closed there) comes to the front as that list, which is what CLEAR_TOP showed too.
 * Only apps checked like this are in the list; the others keep CLEAR_TOP.
 *
 * What it can't know: which game the app really runs. Another game started while one runs there is ignored by Dolphin (its
 * list comes over the running game, with NEW_TASK|CLEAR_TASK too, checked the same day), so after such a start the note says
 * UNKNOWN until the next restart (`after`, Sol's review). A game started in Dolphin by hand is not seen either.
 */
final class RunningGame {
    /** Intent.FLAG_ACTIVITY_CLEAR_TOP (the JVM test has no android.content.Intent). */
    static final int CLEAR_TOP = 0x04000000;
    /** The note after another game's start while one may run there: which game the app runs is not known any more. */
    static final String UNKNOWN = "?";
    private static final String[] IN_PLACE = {"org.dolphinemu.dolphinemu"};

    private RunningGame() {}

    /** Whether a second start of the same game in this app comes back to the running game without CLEAR_TOP. */
    static boolean comesBack(String pkg) {
        for (String p : IN_PLACE) if (p.equals(pkg)) return true;
        return false;
    }

    /** The game's line of the note (`PocketActivity.launchApp`, file `last-app-game-<package>`, one per app). */
    static String note(String pkg, String path) {
        return pkg + "\n" + path;
    }

    /** The note as kept: the game's line, or UNKNOWN, and the boot it is from (no game runs after a restart). */
    static String kept(String game, String boot) {
        return game + "\n@" + boot;
    }

    /**
     * The note after a start in `pkg`, from the note before it (`last`, as `kept`) and this boot (Settings.Global.BOOT_COUNT):
     * this game's, except in an app that `comesBack` when its note of this boot named another game or was UNKNOWN already.
     * Another game started while one runs is ignored by Dolphin, so from then on which game it runs is not known, and it
     * stays so until the next restart (Sol 29.11.: a later start of the new game must not be taken for it running).
     */
    static String after(String last, String pkg, String path, String boot) {
        String now = note(pkg, path);
        if (!comesBack(pkg) || last == null || !last.endsWith("\n@" + boot)) return kept(now, boot);
        return last.equals(kept(now, boot)) ? last : kept(UNKNOWN, boot);
    }

    /** The start's flags: CLEAR_TOP goes only for the game the note of this boot names, in an app that `comesBack`. */
    static int flags(int flags, String last, String pkg, String path, String boot) {
        // Without Android's boot count ("-1") a note could be from before a restart: no resume then (Sol's recheck).
        return comesBack(pkg) && !"-1".equals(boot) && kept(note(pkg, path), boot).equals(last) ? flags & ~CLEAR_TOP : flags;
    }
}
