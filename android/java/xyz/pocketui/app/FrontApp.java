package xyz.pocketui.app;

/**
 * Android extras (docs/ANDROID-EXTRAS.md): which other app `PadWatch` takes as "in front", for the pause menu (`armed`), its
 * presses (`PressGate`) and the landscape hold. Only a window change whose class is an activity moves it
 * (`PadWatch.isActivity`): the RG556's Control Center (com.anbernic.control) puts a not-focusable overlay window up right
 * after an emulator starts, its window change named a view class, and while it counted as in front HOME and SELECT + START
 * opened no pause menu over NetherSX2, ARMSX2 or Dolphin, and as PressGate's owner no later Save went out (RG556,
 * 03.12.2026). Another app's overlay still stops a press that is on its way. Android's own panels are PadWatch's (they move
 * the gate, never the app). No Android types (`ExtrasKeysTest`).
 */
final class FrontApp {
    /** What a window change did (`window`): the app in front changed; a press on its way is stale now. */
    static final int CHANGED = 1, STALE = 2;

    private String app = "";

    /** A window of another app (not ours, not Android's panels) came up; `activity`: its class is an activity of `pkg`. */
    int window(String pkg, boolean activity, PressGate gate) {
        if (pkg == null || pkg.isEmpty()) return 0;
        // The app in front's own windows (its popups and pages) are its: as before, only the gate's owner may come back.
        if (pkg.equals(app)) return gate.window(pkg) ? STALE : 0;
        if (!activity) {
            // Another app's overlay over the game: the emulator keeps the menu and its presses; a press on its way stops.
            gate.move();
            return STALE;
        }
        int r = gate.window(pkg) ? STALE : 0;
        app = pkg;
        return r | CHANGED;
    }

    /** The app in front, "" before the first activity came. */
    String get() {
        return app;
    }

    /** The pause menu is armed: the game we started (`playing`, the handheld view's note) runs in the app in front, and
     *  that app is one whose keys PadWatch handles (`watched`). */
    boolean armed(String playing, boolean watched) {
        return !app.isEmpty() && app.equals(playing) && watched;
    }
}
