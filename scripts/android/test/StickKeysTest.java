package xyz.pocketui.app;

/** The launcher's D-pad keys: two pads beside each other, and a pad that reports its D-pad twice. Run by java-reader-rule.sh, or with javac + java alone. */
public final class StickKeysTest {
    static final int UP = StickKeys.UP, DOWN = StickKeys.DOWN, LEFT = StickKeys.LEFT, RIGHT = StickKeys.RIGHT;
    static void require(boolean value, String message) { if (!value) throw new AssertionError(message); }
    /** The keys, as "+22@3" (Right down, pad 3) and "-22@3" (up). */
    static void is(StickKeys.Key[] got, String wanted, String what) {
        String is = java.util.Arrays.toString(got);
        require(is.equals("[" + wanted + "]"), what + ": got " + is + ", wanted [" + wanted + "]");
    }
    /** The launcher's earlier logic: one direction for all pads. The scenario below is red on it (the failure this class fixes). */
    static final class OneForAll {
        int held;
        int[] update(int next) {
            if (next == held) return new int[] {0, 0};
            int[] out = {held, next};
            held = next;
            return out;
        }
    }
    /** What the view hears, as PocketBase passes it on: the pad's own keys and those made of its hat. */
    static final class View {
        final StickKeys keys = new StickKeys();
        final StringBuilder heard = new StringBuilder();
        void key(int device, int code, boolean down) {
            if (keys.key(device, code, down)) heard.append(new StickKeys.Key(device, code, down)).append(' ');
        }
        void hat(int device, float x, float y) { send(keys.update(device, StickKeys.direction(x, y, 0, 0))); }
        void stick(int device, float x, float y) { send(keys.update(device, StickKeys.direction(0, 0, x, y))); }
        void send(StickKeys.Key[] made) { for (StickKeys.Key k : made) heard.append(k).append(' '); }
        void heard(String wanted, String what) {
            String is = heard.toString().trim();
            require(is.equals(wanted), what + ": got \"" + is + "\", wanted \"" + wanted + "\"");
            heard.setLength(0);
        }
    }
    static void padsBesideEachOther() {
        OneForAll old = new OneForAll();
        old.update(RIGHT);
        require(old.update(0)[0] == RIGHT, "red: with one direction for all pads a still pad lets go of the held key");
        require(StickKeys.direction(1, 0, 0, 0) == RIGHT, "hat right");
        require(StickKeys.direction(0, 0, 0, -1) == UP, "stick up");
        require(StickKeys.direction(0, 0, .3f, .3f) == 0, "a stick near the middle is no key");
        require(StickKeys.direction(0, 1, -1, 0) == DOWN, "the hat wins over the stick");
        StickKeys keys = new StickKeys();
        // Pad 3 holds Right; pad 7 sits still and reports the centre: Right stays down.
        is(keys.update(3, RIGHT), "+22@3", "pad 3 presses right");
        is(keys.update(7, 0), "", "a still pad changes nothing");
        // Both hold Right: the key goes up only when the last lets go, for the pad that pressed it.
        is(keys.update(7, RIGHT), "", "the second pad holds the key already down");
        is(keys.update(3, 0), "", "one lets go, the other still holds");
        is(keys.update(7, 0), "-22@3", "the last lets go");
        // A change of direction on one pad lets go of the old and presses the new.
        is(keys.update(3, UP), "+19@3", "up");
        is(keys.update(3, LEFT), "-19@3, +21@3", "up to left");
        is(keys.releaseAll(), "-21@3", "a pause lets go of what is down");
        is(keys.releaseAll(), "", "and only once");
    }
    static void aDpadReportedTwiceIsOnePress() {
        int[][] all = {{UP, 0, -1}, {DOWN, 0, 1}, {LEFT, -1, 0}, {RIGHT, 1, 0}};
        for (int[] d : all) {
            View v = new View();
            // The key first, as Android sends one press of such a pad, twice in a row.
            for (int tap = 0; tap < 2; tap++) {
                v.key(3, d[0], true); v.hat(3, d[1], d[2]);
                v.hat(3, d[1], d[2]);
                v.key(3, d[0], false); v.hat(3, d[1], d[2]); v.hat(3, 0, 0);
                v.heard("+" + d[0] + "@3 -" + d[0] + "@3", "key first, tap " + tap);
            }
            // The hat first; Android's repeats of the held key add nothing either.
            v.hat(3, d[1], d[2]); v.key(3, d[0], true); v.key(3, d[0], true);
            v.key(3, d[0], false); v.hat(3, 0, 0);
            v.heard("+" + d[0] + "@3 -" + d[0] + "@3", "hat first");
        }
        View v = new View();
        v.key(3, RIGHT, true); v.hat(3, 1, 0); v.key(3, RIGHT, true);
        v.heard("+22@3 +22@3", "the key's own repeat goes on");
        // Over to Down: the hat centring on Right lets go of nothing the key holds.
        v.key(3, DOWN, true); v.hat(3, 1, 1); v.key(3, RIGHT, false); v.hat(3, 0, 1); v.key(3, DOWN, false); v.hat(3, 0, 0);
        v.heard("+20@3 -22@3 -20@3", "right to down");
    }
    static void anotherPadKeepsItsHatAndStick() {
        View v = new View();
        v.key(3, RIGHT, true); v.hat(3, 1, 0);
        v.heard("+22@3", "pad 3 sends both");
        v.hat(7, 1, 0); v.hat(7, 0, 0);
        v.heard("+22@7 -22@7", "pad 7 has only a hat: its press counts, under its own number");
        v.stick(9, 0, -1); v.stick(9, 0, 0);
        v.heard("+19@9 -19@9", "pad 9's stick");
        v.key(3, RIGHT, false); v.hat(3, 0, 0);
        v.heard("-22@3", "pad 3 lets go once");
        v.stick(3, -1, 0); v.stick(3, 0, 0);
        v.heard("+21@3 -21@3", "the stick of the pad with the keys still steers");
    }
    static void aPauseOrAGonePadLeavesNothing() {
        View v = new View();
        v.key(3, RIGHT, true); v.hat(3, 1, 0); v.hat(7, 0, 1);
        v.heard("+22@3 +20@7", "both held");
        v.send(v.keys.releaseAll());
        v.heard("-20@7", "a pause lets go of the hat's key; Android lets go of its own");
        v.hat(3, 1, 0); v.hat(3, 0, 0);
        v.heard("+22@3 -22@3", "after the pause the key held before is forgotten");
        // Pad 3 goes away with key and hat down: pad 7 keeps what it holds, pad 3's next press is one.
        v.hat(3, 1, 0); v.key(3, RIGHT, true); v.hat(7, 0, 1);
        v.heard("+22@3 +20@7", "held again");
        v.send(v.keys.forget(3));
        v.heard("-22@3", "the gone pad's direction is let go");
        v.send(v.keys.forget(3));
        v.heard("", "once");
        v.key(3, RIGHT, true); v.hat(3, 1, 0); v.key(3, RIGHT, false); v.hat(3, 0, 0);
        v.heard("+22@3 -22@3", "back again, one press is one press");
        v.hat(7, 0, 0);
        v.heard("-20@7", "pad 7 lets go itself");
    }
    public static void main(String[] args) {
        padsBesideEachOther();
        aDpadReportedTwiceIsOnePress();
        anotherPadKeepsItsHatAndStick();
        aPauseOrAGonePadLeavesNothing();
        System.out.println("StickKeysTest ok");
    }
}
