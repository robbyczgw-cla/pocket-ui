package xyz.pocketui.app;

public final class VolumeComboTest {
    public static void main(String[] args) {
        VolumeCombo c = new VolumeCombo();
        if (c.brightness()) throw new AssertionError("a volume key alone is the volume");
        c.key(VolumeCombo.START, true);
        if (!c.brightness()) throw new AssertionError("START + Vol is the brightness");
        c.key(VolumeCombo.START, false);
        if (c.brightness()) throw new AssertionError("START let go: the volume again");
        c.key(VolumeCombo.MODE, true);
        if (!c.brightness()) throw new AssertionError("HOME + Vol is the brightness");
        c.key(96, true);
        if (!c.brightness()) throw new AssertionError("another button keeps HOME held");
        c.reset();
        if (c.brightness()) throw new AssertionError("focus lost: nothing held, the next volume key is the volume");
        System.out.println("PASS: START/HOME + Vol is the brightness, Vol alone the volume");
    }
}
