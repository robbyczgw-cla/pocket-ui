package xyz.pocketui.app;

/**
 * START or HOME (the pad's BUTTON_MODE) held while a volume key goes down: the brightness in the player, as Linux's START + Vol
 * and HOME + Vol (`volume_steps::key_moves`); a volume key alone is the volume. Decided here, before the media volume's own
 * checks, so a device with a fixed media volume still has the brightness. No Android classes: tested on the JVM
 * (VolumeComboTest).
 */
final class VolumeCombo {
    static final int START = 108, MODE = 110;
    private boolean start, home;

    /** A key of the pad went down or up. */
    void key(int code, boolean down) {
        if (code == START) start = down;
        else if (code == MODE) home = down;
    }

    /** The window lost the focus or went to the background: a release it didn't see must not leave a key held. */
    void reset() {
        start = false;
        home = false;
    }

    boolean brightness() {
        return start || home;
    }
}
