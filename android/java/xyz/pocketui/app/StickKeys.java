package xyz.pocketui.app;

import java.util.HashMap;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;
import java.util.TreeMap;

/**
 * The launcher turns a pad's hat and left stick into D-pad keys. Each pad has its own direction: a second pad that is
 * sitting still (its stick jitters back to centre) must not let go of the direction the first one is holding, and a key
 * stays down until the last pad holding that direction lets go. A pad that reports its D-pad as keys and as a hat makes
 * one press of it: whichever comes first counts, the other stays quiet until it lets go. Every key made here carries the
 * pad it comes from. No Android classes: tested on the JVM (StickKeysTest).
 *
 * <p>This is for joystick motion that reaches the Activity. While the native view has the input queue, winit reads the
 * axes itself and the view keeps the same rule ({@code android/handheld/pad_once.rs}).
 */
final class StickKeys {
    static final int UP = 19, DOWN = 20, LEFT = 21, RIGHT = 22;
    /** A key to press or let go of, and the pad it belongs to. */
    static final class Key {
        final int device, code;
        final boolean down;
        Key(int device, int code, boolean down) { this.device = device; this.code = code; this.down = down; }
        @Override public String toString() { return (down ? "+" : "-") + code + "@" + device; }
    }
    /** Where each pad's hat or stick stands, and the direction key it holds with that (none while its own D-pad key does). */
    private final Map<Integer, Integer> stands = new HashMap<>(), held = new HashMap<>();
    /** The D-pad keys each pad holds itself, and those of them its hat had pressed already. */
    private final Map<Integer, Set<Integer>> keys = new HashMap<>(), quiet = new HashMap<>();
    /** The keys down by a hat or stick, and the pad that pressed each: its release names the same pad. */
    private final Map<Integer, Integer> pressed = new TreeMap<>();

    static boolean isDpad(int key) { return key >= UP && key <= RIGHT; }

    /** The direction key of a hat/stick position, 0 for none. The hat wins over the stick, the longer axis over the shorter. */
    static int direction(float hatX, float hatY, float stickX, float stickY) {
        float y = Math.abs(hatY) < .5f ? stickY : hatY;
        float x = Math.abs(hatX) < .5f ? stickX : hatX;
        return Math.abs(x) > Math.abs(y) ? (x < -.55f ? LEFT : x > .55f ? RIGHT : 0) : (y < -.55f ? UP : y > .55f ? DOWN : 0);
    }

    private static boolean has(Map<Integer, Set<Integer>> of, int device, int key) {
        Set<Integer> set = of.get(device);
        return set != null && set.contains(key);
    }

    /** A pad's own D-pad key went down (Android's repeats too) or up: whether it goes on, false when its hat made it. */
    boolean key(int device, int key, boolean down) {
        if (!isDpad(key)) return true;
        if (down) {
            if (!keys.computeIfAbsent(device, d -> new HashSet<>()).add(key)) return !has(quiet, device, key);
            Integer hat = held.get(device);
            if (hat == null || hat != key) return true;
            quiet.computeIfAbsent(device, d -> new HashSet<>()).add(key);
            return false;
        }
        if (has(keys, device, key)) keys.get(device).remove(key);
        return !has(quiet, device, key) || !quiet.get(device).remove(key);
    }

    /** A pad's hat or stick moved: the keys to let go of and to press, in this order. */
    Key[] update(int device, int next) {
        Integer stood = next == 0 ? stands.remove(device) : stands.put(device, next);
        if ((stood == null ? 0 : stood) == next) return new Key[0];
        return hold(device, next != 0 && has(keys, device, next) ? 0 : next);
    }

    private Key[] hold(int device, int next) {
        Integer had = next == 0 ? held.remove(device) : held.put(device, next);
        Key release = null, press = null;
        if (had != null && had != next && !held.containsValue(had)) release = new Key(pressed.remove(had), had, false);
        if (next != 0 && !pressed.containsKey(next)) {
            pressed.put(next, device);
            press = new Key(device, next, true);
        }
        return release == null ? press == null ? new Key[0] : new Key[] {press}
            : press == null ? new Key[] {release} : new Key[] {release, press};
    }

    /** A pad went away: what it alone held is let go, and nothing of it is remembered. */
    Key[] forget(int device) {
        stands.remove(device);
        keys.remove(device);
        quiet.remove(device);
        return hold(device, 0);
    }

    /** Every direction down at the moment, each once (the activity pauses); nothing is held afterwards. */
    Key[] releaseAll() {
        Key[] out = new Key[pressed.size()];
        int i = 0;
        for (Map.Entry<Integer, Integer> e : pressed.entrySet()) out[i++] = new Key(e.getValue(), e.getKey(), false);
        stands.clear(); held.clear(); keys.clear(); quiet.clear(); pressed.clear();
        return out;
    }
}
