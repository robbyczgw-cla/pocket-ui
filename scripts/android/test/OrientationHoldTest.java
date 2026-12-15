package xyz.pocketui.app;

/**
 * The landscape hold for an emulator app (OrientationHold.wanted). Runs on the JVM: javac -cp android.jar -d out
 * android/java/xyz/pocketui/app/Orientation.java android/java/xyz/pocketui/app/OrientationHold.java
 * scripts/android/test/OrientationHoldTest.java && java -cp out:android.jar xyz.pocketui.app.OrientationHoldTest
 */
public final class OrientationHoldTest {
    static void require(boolean value, String message) { if (!value) throw new AssertionError(message); }

    public static void main(String[] args) {
        // Before 02.12.2026 nothing was held: NetherSX2 on the RG556 (upright panel, its own pad) came up turned.
        require(OrientationHold.wanted(true, true, false) == Orientation.SENSOR_LANDSCAPE, "our game in front with a pad: landscape, either way up");
        // Not our game in front (the shelf, another app, Android's home): nothing of ours decides the turn.
        for (int bits = 0; bits < 4; bits++) {
            boolean controller = (bits & 1) != 0, square = (bits & 2) != 0;
            require(OrientationHold.wanted(false, controller, square) == Orientation.UNSPECIFIED, "not armed holds nothing");
        }
        // A phone without a pad turns freely in the emulator too, and a square panel (RG Rotate) follows the system's turn.
        require(OrientationHold.wanted(true, false, false) == Orientation.UNSPECIFIED, "no pad: the emulator's own turn");
        require(OrientationHold.wanted(true, true, true) == Orientation.UNSPECIFIED, "square panel: the system's turn");
        // Only the PS1 and PS2 apps: Azahar keeps its own portrait choice, Dolphin asks for landscape itself.
        for (String pkg : new String[]{"xyz.aethersx2.android", "xyz.nethersx2.android", "com.armsx2", "come.nanodata.armsx2", "com.armsx2.nightly", "com.github.stenzek.duckstation"})
            require(OrientationHold.holds(pkg), pkg + " is held");
        for (String pkg : new String[]{"org.azahar_emu.azahar", "org.dolphinemu.dolphinemu", "org.ppsspp.ppsspp", "com.retroarch.aarch64", "com.rfandango.haku_x", "me.magnum.melondualds", "me.magnum.melondualds.nightly", "me.magnum.melondualds.playstore", "io.github.gopher64.gopher64", "com.joeysretro.joey64", "org.mupen64plusae.v3.fzurita.pro", "org.mupen64plusae.v3.fzurita", "org.mupen64plusae.v3.alpha", ""})
            require(!OrientationHold.holds(pkg), pkg + " is not held");
        System.out.println("OrientationHoldTest ok");
    }
}
