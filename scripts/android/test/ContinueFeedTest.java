package xyz.pocketui.app;

import java.io.File;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;

/** The home screen's Continue on the JVM (ContinueFeed, docs/ANDROID-CONTINUE-WIDGET.md): the list the handheld view writes is
 *  read as written, a missing or broken list is the empty state (never a gap), pictures can't name a file outside the folder,
 *  and a start Android replays from Recents starts no game. */
public final class ContinueFeedTest {
    private static void expect(String name, boolean ok) {
        if (!ok) throw new AssertionError(name);
    }

    private static File dir(String name, String json) throws Exception {
        // As on the device: files/handheld/continue, kids.json in files/handheld.
        File d = new File(Files.createTempDirectory("continue-" + name).toFile(), "continue");
        d.mkdirs();
        if (json != null) Files.write(new File(d, "feed.json").toPath(), json.getBytes(StandardCharsets.UTF_8));
        return d;
    }

    /** The list as src/android_handheld/continue_feed.rs writes it (serde, pretty). */
    private static final String FEED = "{\n  \"version\": 1,\n  \"kids\": false,\n  \"games\": [\n"
        + "    {\"system\": \"snes\", \"system_name\": \"SNES\", \"name\": \"Super Metroid\", \"path\": \"/storage/emulated/0/ROMs/snes/Super Metroid.sfc\", \"action\": \"continue\", \"case\": \"case-00ff00ff00ff00ff.png\", \"icon\": \"icon-00ff00ff00ff00ff.png\"},\n"
        + "    {\"system\": \"gamecube\", \"system_name\": \"GameCube\", \"name\": \"Wind Waker\", \"path\": \"/storage/emulated/0/ROMs/gc/ww.rvz\", \"action\": \"play\", \"case\": \"\", \"icon\": \"\"},\n"
        + "    {\"system\": \"android\", \"system_name\": \"Android\", \"name\": \"Stardew\", \"path\": \"/x/android/com.stardew.app\", \"action\": \"open\", \"case\": \"../../shared_prefs/x.png\", \"icon\": \"/etc/passwd\"}\n"
        + "  ]\n}\n";

    public static void main(String[] args) throws Exception {
        File d = dir("full", FEED);
        Files.write(new File(d, "case-00ff00ff00ff00ff.png").toPath(), new byte[] {1});
        ContinueFeed f = ContinueFeed.read(d);
        expect("three games read", f.games.size() == 3);
        expect("newest first", f.first().name.equals("Super Metroid"));
        expect("a moment says Continue", f.games.get(0).action == ContinueFeed.Action.CONTINUE);
        expect("another emulator app says Play, never Continue", f.games.get(1).action == ContinueFeed.Action.PLAY);
        expect("an Android game says Open", f.games.get(2).action == ContinueFeed.Action.OPEN);
        expect("the console's name", f.games.get(1).systemName.equals("GameCube"));
        expect("its case is found", f.file(f.games.get(0).caseFile) != null);
        expect("no case: the plain card", f.file(f.games.get(1).caseFile) == null);
        expect("a picture can't leave the folder", f.games.get(2).caseFile.isEmpty() && f.games.get(2).iconFile.isEmpty());
        expect("not kids", !f.kids);

        expect("no list yet: empty", ContinueFeed.read(dir("none", null)).games.isEmpty());
        expect("broken list: empty", ContinueFeed.read(dir("broken", "{\"version\": 1, \"games\": [")).games.isEmpty());
        expect("another layout: empty", ContinueFeed.read(dir("v2", FEED.replace("\"version\": 1", "\"version\": 2"))).games.isEmpty());
        ContinueFeed kids = ContinueFeed.read(dir("kids", "{\"version\": 1, \"kids\": true, \"games\": []}"));
        expect("kids mode with nothing played: empty, and said as kids mode", kids.games.isEmpty() && kids.kids && kids.first() == null);
        StringBuilder many = new StringBuilder("{\"version\": 1, \"games\": [");
        for (int i = 0; i < 9; i++) many.append(i == 0 ? "" : ",").append("{\"name\": \"G").append(i).append("\", \"path\": \"/g").append(i).append("\"}");
        expect("at most four", ContinueFeed.read(dir("many", many + "]}")).games.size() == 4);
        expect("an entry without a path is skipped", ContinueFeed.read(dir("nopath", "{\"version\": 1, \"games\": [{\"name\": \"X\"}]}")).games.isEmpty());

        // Kids Mode switched on after the list was written: only the picked games, said as kids mode.
        File k = dir("kids-now", FEED);
        Files.write(new File(k.getParentFile(), "kids.json").toPath(), "{\"on\": true, \"pin\": \"1234\", \"games\": [\"/storage/emulated/0/ROMs/gc/ww.rvz\"]}".getBytes(StandardCharsets.UTF_8));
        ContinueFeed kf = ContinueFeed.read(k);
        expect("kids mode now: only the picked game", kf.kids && kf.games.size() == 1 && kf.first().name.equals("Wind Waker") && !kf.lists("/storage/emulated/0/ROMs/snes/Super Metroid.sfc"));
        Files.write(new File(k.getParentFile(), "kids.json").toPath(), "{\"on\": false, \"games\": []}".getBytes(StandardCharsets.UTF_8));
        expect("kids mode off: the whole list", ContinueFeed.read(k).games.size() == 3 && !ContinueFeed.read(k).kids);
        Files.write(new File(k.getParentFile(), "kids.json").toPath(), "{\"on\": true, \"games\": []}".getBytes(StandardCharsets.UTF_8));
        expect("kids mode, nothing picked: empty", ContinueFeed.read(k).games.isEmpty() && ContinueFeed.read(k).kids);

        String p = "/storage/emulated/0/ROMs/snes/Super Metroid.sfc";
        expect("our action starts the game", p.equals(ContinueFeed.asked(ContinueFeed.ACTION, 0x10000000, p)));
        expect("replayed from Recents: no start", ContinueFeed.asked(ContinueFeed.ACTION, ContinueFeed.FROM_HISTORY | 0x10000000, p) == null);
        expect("the launcher's own start: no game", ContinueFeed.asked("android.intent.action.MAIN", 0, p) == null);
        expect("no path: no game", ContinueFeed.asked(ContinueFeed.ACTION, 0, "") == null && ContinueFeed.asked(ContinueFeed.ACTION, 0, null) == null);
        expect("a shortcut keeps its id", ContinueFeed.shortcutId(p).equals(ContinueFeed.shortcutId(p)) && !ContinueFeed.shortcutId(p).equals(ContinueFeed.shortcutId("/x")));
        expect("two games never share a shortcut (Aa/BB share String.hashCode)", !ContinueFeed.shortcutId("/r/Aa.sfc").equals(ContinueFeed.shortcutId("/r/BB.sfc")));
        expect("only listed games start", f.lists("/storage/emulated/0/ROMs/gc/ww.rvz") && !f.lists("/sdcard/Download/other.sfc"));
        File h = dir("playing", null).getParentFile();
        expect("no note: no game runs", ContinueFeed.playing(h) == null);
        Files.write(new File(h, "android-playing.json").toPath(), ("{\"path\": \"" + p + "\", \"system\": \"snes\", \"at\": 1}").getBytes(StandardCharsets.UTF_8));
        expect("the note names the game that runs", p.equals(ContinueFeed.playing(h)));
        Files.write(new File(h, "android-playing.json").toPath(), "{\"path\": ".getBytes(StandardCharsets.UTF_8));
        expect("a broken note: none", ContinueFeed.playing(h) == null);
        System.out.println("ContinueFeedTest ok");
    }
}
