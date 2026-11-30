package xyz.pocketui.app;

import java.util.Properties;

/**
 * Android extras (docs/ANDROID-EXTRAS.md): the switches' writes to Android's global settings and the journal of Android's
 * values before pocket-ui changed them (`files/extras/before.properties`, key `global/<setting>`). No Android types
 * (`scripts/android/test/ExtrasKeysTest.java`).
 */
final class ExtrasJournal {
    /** Android's global settings. */
    interface Global {
        String get(String name);

        /** False (or a SecurityException) when Android did not take the value. */
        boolean put(String name, String value);
    }

    /** Keeps the journal on disk; false when it could not. */
    interface Save {
        boolean save(Properties journal);
    }

    /** The journal's mark for a setting Android did not have. */
    static final String UNSET = "\u0000";

    /** A switch: the global settings it writes and their values while it is on. */
    static final String[][] SWITCHES = {
        {"heads_up", "heads_up_notifications_enabled", "0"},
        {"animations", "window_animation_scale", "0", "transition_animation_scale", "0", "animator_duration_scale", "0"},
        {"awake", "stay_on_while_plugged_in", "7"},
        // policy_control: hidden bars for every app; Android 11 (API 30) removed it.
        {"bars", "policy_control", "immersive.full=*"},
    };

    private ExtrasJournal() { }

    static String[] switchOf(String name) {
        for (String[] s : SWITCHES) if (s[0].equals(name)) return s;
        return null;
    }

    /**
     * `now` counts as the switch's value `on`: a scale of 0 also as "0.0"; Stay awake is a bitmask of chargers, so any value
     * but 0 is awake on some charger.
     */
    static boolean isOn(String setting, String now, String on) {
        if (now == null) return false;
        if (setting.equals("stay_on_while_plugged_in")) return !now.trim().matches("0*");
        return now.equals(on) || (on.equals("0") && now.matches("0(\\.0+)?"));
    }

    /** `sw` = {name, setting, value while on, setting, value while on, ...}: on when Android has every value. */
    static boolean switchOn(String[] sw, Global g) {
        for (int i = 1; i < sw.length; i += 2) if (!isOn(sw[i], g.get(sw[i]), sw[i + 1])) return false;
        return true;
    }

    /** Android's default for a setting it did not have before (so that one comes back as the default, not "unset"). */
    static String defaultOf(String setting) {
        switch (setting) {
            case "heads_up_notifications_enabled": return "1";
            case "stay_on_while_plugged_in": return "0";
            case "policy_control": return "";
            default: return "1";
        }
    }

    private static String back(String old, String setting) {
        return old == null || old.equals(UNSET) ? defaultOf(setting) : old;
    }

    private static boolean write(Global g, String setting, String value) {
        try {
            return g.put(setting, value);
        } catch (SecurityException e) {
            return false;
        }
    }

    /** Android has `value` already (a journaled UNSET: Android's default, or still unset). */
    private static boolean has(String now, String value, String setting) {
        if (value.equals(UNSET)) return now == null || now.equals(defaultOf(setting));
        return value.equals(now);
    }

    /**
     * A switch on or off; "" or why not. The journal (`journal`, null when it could not be read) keeps Android's value of
     * each setting before pocket-ui first changed it, saved before the change. Every decision comes from one read of
     * Android's values, and only settings with a journaled old value are written; settings skipped on that read keep any
     * change made in Android meanwhile (a journaled one may still be written over a newer value; Take back returns its old
     * value).
     *
     * - On writes only the settings not on yet, each journaled first; the ones already on stay unjournaled.
     * - Off of a switch pocket-ui changed handles exactly its journaled settings: Android's old value back when that is
     *   off (the entry goes), else Android's default (the entry stays for `takeBack`). The others stay as they are.
     * - Off of a switch the player turned on in Android (nothing journaled): every setting journaled, then the defaults.
     * - Off of a switch already off and never changed here touches nothing.
     * - A restore entry (old value Off) whose old value Android has again (a refused On, a restore whose save failed) goes
     *   without a write. An entry whose old value is On stays after a refused Off: the pending Off of the player's own
     *   setting (`takeBack` drops it without a write while Android has that value).
     */
    static String set(String[] sw, boolean on, Properties journal, Global g, Save save) {
        if (journal == null) return "Could not read Android's old settings";
        int n = sw.length / 2;
        String[] now = new String[n];
        boolean any = false, allOn = true;
        for (int k = 0; k < n; k++) {
            String setting = sw[1 + 2 * k];
            now[k] = g.get(setting);
            any |= journal.containsKey("global/" + setting);
            allOn &= isOn(setting, now[k], sw[2 + 2 * k]);
        }
        boolean theirs = !on && !any && allOn;
        // Journal first, all at once, before Android changes.
        boolean added = false;
        for (int k = 0; k < n; k++) {
            String setting = sw[1 + 2 * k], key = "global/" + setting;
            if (journal.containsKey(key) || !(on ? !isOn(setting, now[k], sw[2 + 2 * k]) : theirs)) continue;
            journal.setProperty(key, now[k] == null ? UNSET : now[k]);
            added = true;
        }
        if (added && !save.save(journal)) return "Could not keep Android's old setting";
        boolean refused = false, dropped = false;
        for (int k = 0; k < n; k++) {
            String setting = sw[1 + 2 * k], value = sw[2 + 2 * k], key = "global/" + setting, old = journal.getProperty(key);
            if (old == null) continue;
            if (on) {
                if (!isOn(setting, now[k], value)) refused |= !write(g, setting, value);
            } else if (isOn(setting, old.equals(UNSET) ? null : old, value)) {
                if (!defaultOf(setting).equals(now[k])) refused |= !write(g, setting, defaultOf(setting));
            } else if (has(now[k], old, setting) || write(g, setting, back(old, setting))) {
                journal.remove(key);
                dropped = true;
            } else refused = true;
        }
        if (refused) {
            // A restore entry whose old value Android still has (a refused On) needs no undoing. An entry whose old value is On
            // stays: it is the pending Off of the player's own setting, so a later Off still ends it Off (`takeBack` drops it
            // without a write while Android has that value).
            for (int k = 0; k < n; k++) {
                String setting = sw[1 + 2 * k], key = "global/" + setting, old = journal.getProperty(key);
                if (old != null && !isOn(setting, old.equals(UNSET) ? null : old, sw[2 + 2 * k]) && has(g.get(setting), old, setting)) {
                    journal.remove(key);
                    dropped = true;
                }
            }
        }
        if (dropped && !save.save(journal)) {
            return on ? "Could not update the list of Android's old settings"
                : "Switched off, but could not update the list of Android's old settings";
        }
        return refused ? "Android refused the change" : "";
    }

    /**
     * The ADB grant about to be taken back (while pocket-ui can still write): every journaled setting gets Android's value
     * from before (one Android already has goes without a write); the player's own settings, never changed here, stay as
     * they are. "" only when every one is back and the journal is saved; else why, the unrestored entries stay, and the
     * grant must stay too.
     */
    static String takeBack(String[][] switches, Properties journal, Global g, Save save) {
        if (journal == null) return "Could not read Android's old settings";
        boolean refused = false, dropped = false;
        for (String[] sw : switches) {
            for (int i = 1; i < sw.length; i += 2) {
                String key = "global/" + sw[i];
                String old = journal.getProperty(key);
                if (old == null) continue;
                if (has(g.get(sw[i]), old, sw[i]) || write(g, sw[i], back(old, sw[i]))) {
                    journal.remove(key);
                    dropped = true;
                } else refused = true;
            }
        }
        if (dropped && !save.save(journal)) return "Could not update the list of Android's old settings";
        return refused ? "Android refused to put a setting back" : "";
    }
}
