package xyz.pocketui.app;

import java.io.File;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/**
 * The home screen's Continue (docs/ANDROID-CONTINUE-WIDGET.md): the list the handheld view writes as it goes behind another
 * app (src/android_handheld/continue_feed.rs), read here for the widget, the app shortcuts and the Quick Settings tile. Each
 * game names its case front and its shortcut icon, PNGs the view painted beside the list. Plain Java over files and org.json
 * for the JVM test (scripts/android/test/ContinueFeedTest.java).
 *
 * A tap opens HandheldActivity with ACTION and the game's path; the view starts it only when it is still on the list the
 * shelf would offer (`continue_feed::pick`), so a path from another app starts nothing.
 */
final class ContinueFeed {
    /** The intent's action and its extra (HandheldActivity.noteContinue). */
    static final String ACTION = "xyz.pocketui.app.CONTINUE";
    static final String EXTRA_PATH = "path";
    /** Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY (the JVM test has no android.content.Intent). */
    static final int FROM_HISTORY = 0x00100000;
    /** The list's layout this reads (continue_feed::VERSION). */
    static final int VERSION = 1;
    /** From this width (dp) the widget is the wide card, else the small one (2x2). */
    static final int WIDE_DP = 220;

    /** What a tap does, as the view said it: only a game with a moment in our player says "Continue". */
    enum Action { CONTINUE, PLAY, OPEN }

    static final class Game {
        final String system, systemName, name, path, caseFile, iconFile;
        final Action action;
        Game(String system, String systemName, String name, String path, Action action, String caseFile, String iconFile) {
            this.system = system; this.systemName = systemName; this.name = name; this.path = path;
            this.action = action; this.caseFile = caseFile; this.iconFile = iconFile;
        }
    }

    final boolean kids;
    final List<Game> games;
    /** The folder the pictures are in. */
    final File dir;

    private ContinueFeed(File dir, boolean kids, List<Game> games) { this.dir = dir; this.kids = kids; this.games = games; }

    /** The view's folder for it: `files/handheld/continue`. */
    static File dir(File filesDir) { return new File(new File(filesDir, "handheld"), "continue"); }

    /** The list in `dir`; a missing, unreadable or other layout's list is empty (the widget's empty state, never a gap).
     *  Kids Mode as `kids.json` beside it says now (`kids`), over whatever list was written before: switched on a moment ago,
     *  before the view wrote its new list, the home screen still shows only the picked games (Sol's recheck 03.12.). */
    static ContinueFeed read(File dir) {
        File file = new File(dir, "feed.json");
        ContinueFeed feed;
        try {
            if (!file.isFile() || file.length() > 256 * 1024) feed = empty(dir);
            else feed = parse(dir, new String(java.nio.file.Files.readAllBytes(file.toPath()), "UTF-8"));
        } catch (java.io.IOException | RuntimeException e) {
            feed = empty(dir);
        }
        return feed.only(kids(dir.getParentFile()));
    }

    /** The games Kids Mode allows (`kids.json` in the view's folder: `on` and `games`), or null while it is off. A file that
     *  can't be read is the mode off, as the view reads it (`kids::Config::load`). */
    static java.util.Set<String> kids(File handheld) {
        File file = handheld == null ? null : new File(handheld, "kids.json");
        try {
            if (file == null || !file.isFile() || file.length() > 256 * 1024) return null;
            org.json.JSONObject o = new org.json.JSONObject(new String(java.nio.file.Files.readAllBytes(file.toPath()), "UTF-8"));
            if (!o.optBoolean("on")) return null;
            java.util.Set<String> picked = new java.util.HashSet<>();
            org.json.JSONArray games = o.optJSONArray("games");
            for (int i = 0; games != null && i < games.length(); i++) picked.add(games.optString(i));
            return picked;
        } catch (java.io.IOException | org.json.JSONException | RuntimeException e) {
            return null;
        }
    }

    /** This list with only the `picked` games, said as Kids Mode; itself when `picked` is null (the mode is off). */
    ContinueFeed only(java.util.Set<String> picked) {
        if (picked == null) return this;
        List<Game> kept = new ArrayList<>();
        for (Game g : games) if (picked.contains(g.path)) kept.add(g);
        return new ContinueFeed(dir, true, Collections.unmodifiableList(kept));
    }

    static ContinueFeed empty(File dir) { return new ContinueFeed(dir, false, Collections.<Game>emptyList()); }

    static ContinueFeed parse(File dir, String json) {
        try {
            org.json.JSONObject o = new org.json.JSONObject(json);
            if (o.optInt("version") != VERSION) return empty(dir);
            org.json.JSONArray list = o.optJSONArray("games");
            List<Game> games = new ArrayList<>();
            for (int i = 0; list != null && i < list.length() && games.size() < 4; i++) {
                org.json.JSONObject g = list.optJSONObject(i);
                if (g == null) continue;
                String path = g.optString("path"), name = g.optString("name");
                if (path.isEmpty() || name.isEmpty()) continue;
                games.add(new Game(g.optString("system"), g.optString("system_name"), name, path, action(g.optString("action")),
                    picture(g.optString("case")), picture(g.optString("icon"))));
            }
            return new ContinueFeed(dir, o.optBoolean("kids"), Collections.unmodifiableList(games));
        } catch (org.json.JSONException e) {
            return empty(dir);
        }
    }

    private static Action action(String s) {
        if ("continue".equals(s)) return Action.CONTINUE;
        if ("open".equals(s)) return Action.OPEN;
        return Action.PLAY;
    }

    /** A picture's name as the view writes them (case-<hex>.png): nothing else, so no path leaves the folder. */
    static String picture(String name) {
        return name != null && name.matches("(case|icon)-[0-9a-f]{1,32}\\.png") ? name : "";
    }

    /** The file of a picture, or null when the game has none (the widget shows the plain card then). */
    File file(String picture) {
        if (picture.isEmpty()) return null;
        File f = new File(dir, picture);
        return f.isFile() ? f : null;
    }

    Game first() { return games.isEmpty() ? null : games.get(0); }

    /** Whether `path` is one of the list's games: only those are started from the home screen. */
    boolean lists(String path) {
        for (Game g : games) if (g.path.equals(path)) return true;
        return false;
    }

    /** The game the player has now, from the view's note (`android-playing.json` in `files/handheld`, written at a start and
     *  taken when the view is back), or null. */
    static String playing(File handheld) {
        File note = new File(handheld, "android-playing.json");
        try {
            if (!note.isFile() || note.length() > 64 * 1024) return null;
            String path = new org.json.JSONObject(new String(java.nio.file.Files.readAllBytes(note.toPath()), "UTF-8")).optString("path");
            return path.isEmpty() ? null : path;
        } catch (java.io.IOException | org.json.JSONException | RuntimeException e) {
            return null;
        }
    }

    /** The path a start asks for, or null: only our action, and never one Android replays from Recents (the task's first
     *  intent comes again then, and the game would start again by itself). */
    static String asked(String action, int flags, String path) {
        if (!ACTION.equals(action) || (flags & FROM_HISTORY) != 0 || path == null || path.isEmpty()) return null;
        return path;
    }

    /** The shortcut's id for a game: stable while it is on the list (a launcher keeps a pinned one by it), and two games
     *  never share one (Sol 03.12.: String.hashCode gave "Aa.sfc" and "BB.sfc" the same, and a pin moved to the other). */
    static String shortcutId(String path) {
        try {
            byte[] d = java.security.MessageDigest.getInstance("SHA-256").digest(path.getBytes("UTF-8"));
            StringBuilder b = new StringBuilder("continue-");
            for (int i = 0; i < 12; i++) b.append(String.format("%02x", d[i] & 0xff));
            return b.toString();
        } catch (java.security.NoSuchAlgorithmException | java.io.UnsupportedEncodingException e) {
            throw new IllegalStateException(e);
        }
    }
}
