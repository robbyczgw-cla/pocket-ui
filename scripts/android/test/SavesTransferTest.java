package xyz.pocketui.app;

import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.zip.*;
import org.json.*;

/**
 * Settings, Saves on the JVM: the real {@link SavesTransfer} and {@link SaveBackup} with real files. The picked backup stays at
 * hand until the import ended, whatever the player answers and however often; the finished ZIP holds what Rust planned and
 * nothing else. Run by {@code scripts/android/test/java-reader-rule.sh} with an empty folder and Rust's export plan.
 */
public final class SavesTransferTest {
    static final String ZELDA = "00000000000000aa", MARIO = "00000000000000bb";
    static final String[] PRIVATE = {"Zelda.pstate.auto.z.held", ".pui-0123456789abcdef-1.new", ".pui-empty/notes.txt", ".pui-empty/a/b.srm"};

    static void require(boolean ok, String why) { if (!ok) throw new AssertionError(why); }
    static byte[] utf8(String s) { return s.getBytes(StandardCharsets.UTF_8); }

    /** Every file below a folder with its bytes. */
    static Map<String, String> tree(File dir) throws IOException {
        Map<String, String> all = new TreeMap<>();
        if (dir.isDirectory()) try (java.util.stream.Stream<Path> found = Files.walk(dir.toPath())) {
            for (Object p : found.toArray()) if (Files.isRegularFile((Path) p))
                all.put(dir.toPath().relativize((Path) p).toString(), new String(Files.readAllBytes((Path) p), StandardCharsets.UTF_8));
        }
        return all;
    }
    static Map<String, String> unzip(File zip) throws IOException {
        Map<String, String> all = new TreeMap<>();
        try (ZipInputStream in = new ZipInputStream(new FileInputStream(zip))) {
            for (ZipEntry e; (e = in.getNextEntry()) != null; ) {
                ByteArrayOutputStream bytes = new ByteArrayOutputStream();
                byte[] block = new byte[4096];
                for (int n; (n = in.read(block)) > 0; ) bytes.write(block, 0, n);
                require(all.put(e.getName(), new String(bytes.toByteArray(), StandardCharsets.UTF_8)) == null, e.getName() + " is there twice");
            }
        }
        return all;
    }
    /** What Rust sends after an answer: these games' files go into the phone. */
    static String take(String... entries) throws Exception {
        JSONArray take = new JSONArray(), place = new JSONArray();
        Set<String> folders = new TreeSet<>();
        for (String e : entries) {
            take.put(new JSONObject().put("entry", e).put("to", e).put("written", 1700000000000L));
            folders.add(e.substring(0, e.indexOf('/') + 17));
        }
        for (String f : folders) place.put(f);
        return new JSONObject().put("take", take).put("remove", new JSONArray()).put("place", place).toString();
    }
    static String run(SavesTransfer saves, Runnable work) { work.run(); return saves.takeStatus(); }

    public static void main(String[] args) throws Exception {
        File root = new File(args[0]);
        String planned = new String(Files.readAllBytes(Paths.get(args[1])), StandardCharsets.UTF_8);
        File phone = new File(root, "phone"), zip = new File(root, "backup.zip");
        JavaReaderRule.ContextFixture c = new JavaReaderRule.ContextFixture(new File(root, "context"));
        SavesTransfer saves = new SavesTransfer();

        // The finished ZIP of a phone that has private files beside its moments.
        JSONArray files = new JSONObject(planned).getJSONArray("files");
        Map<String, String> expected = new TreeMap<>();
        for (int i = 0; i < files.length(); i++) {
            String name = files.getJSONArray(i).getString(0);
            expected.put(name, "bytes of " + name);
            JavaReaderRule.put(new File(phone, name), utf8("bytes of " + name));
        }
        for (String name : PRIVATE) JavaReaderRule.put(new File(phone, "states/" + ZELDA + "/" + name), utf8("private"));
        Map<String, String> before = tree(phone);
        String plan = planned.replace("{files}", phone.getAbsolutePath());
        expected.put(SaveBackup.MANIFEST, new JSONObject(plan).getString("manifest"));
        require(run(saves, saves.write(c.resolver, JavaReaderRule.uri(zip), plan)).equals("exported"), "the export failed");
        require(unzip(zip).equals(expected), "the finished ZIP holds " + unzip(zip).keySet());
        require(tree(phone).equals(before), "an export changed the phone's files");

        // Picked, listed, answered, and asked again because a save here changed meanwhile: the same file both times.
        String one = "saves/" + ZELDA + "/Zelda.srm", two = "states/" + MARIO + "/Mario.pstate.auto.z";
        File fresh = new File(root, "fresh"), part = new File(fresh, "import.part");
        fresh.mkdirs();
        saves.pick();
        require(saves.takeStatus().isEmpty(), "a pick said something");
        String listed = run(saves, saves.list(c.resolver, JavaReaderRule.uri(zip)));
        require(listed.startsWith("listed\n") && listed.contains("Zelda.srm"), "not listed: " + listed);
        require(saves.takeStatus().isEmpty(), "an outcome is said twice");
        String[][] answers = {{two}, {one, two}, {one}, {two}};
        for (int i = 0; i < answers.length; i++) {
            require(run(saves, saves.unpack(c.resolver, fresh, take(answers[i]))).equals("unpacked"), "the picked backup is gone after answer " + i);
            Map<String, String> want = new TreeMap<>();
            for (String name : answers[i]) want.put(name, expected.get(name));
            require(tree(part).equals(want), "answer " + (i + 1) + " unpacked " + tree(part).keySet());
        }
        // Half a slot of an import a kill ended, in a folder that can be written but not listed now: it never comes along with this one.
        File half = new File(part, "states/" + MARIO + "/Mario.pstate2"), locked = half.getParentFile();
        JavaReaderRule.put(half, utf8("half"));
        require(locked.setReadable(false), "the folder can't be hidden");
        String over = run(saves, saves.unpack(c.resolver, fresh, take(two)));
        if (locked.exists()) require(locked.setReadable(true), "the folder can't be shown");
        Map<String, String> only = new TreeMap<>();
        only.put(two, expected.get(two));
        // Root lists such a folder all the same, and clears it.
        require(over.equals("import-failed") || tree(part).equals(only), over + " with " + tree(part).keySet());
        require(run(saves, saves.unpack(c.resolver, fresh, take(two))).equals("unpacked") && tree(part).equals(only), "what was left came along: " + tree(part).keySet());
        // Cancelled while it unpacks: nothing is said, and nothing half stays.
        Runnable late = saves.unpack(c.resolver, fresh, take(one, two));
        saves.cancel();
        late.run();
        require(saves.takeStatus().isEmpty() && !part.exists(), "a cancelled import went on");
        // The import is over, and with it the player's choice of a file.
        require(run(saves, saves.unpack(c.resolver, fresh, take(one))).equals("import-failed") && !part.exists(), "an ended import still has its file");

        // The file can't be read any more when the player answers again (Android took the grant back, the card is out).
        saves.list(c.resolver, JavaReaderRule.uri(zip)).run();
        saves.takeStatus();
        require(run(saves, saves.unpack(c.resolver, fresh, take(one))).equals("unpacked"), "not unpacked");
        c.resolver.nullStream = zip.getAbsoluteFile();
        require(run(saves, saves.unpack(c.resolver, fresh, take(one))).equals("import-failed") && !part.exists(), "a file nobody gives was unpacked");
        c.resolver.nullStream = null;
        c.resolver.failingStream = zip.getAbsoluteFile();
        require(run(saves, saves.unpack(c.resolver, fresh, take(one))).equals("import-failed") && !part.exists(), "half a file was unpacked");
        c.resolver.failingStream = null;
        require(zip.delete(), "the backup can't be removed");
        require(run(saves, saves.unpack(c.resolver, fresh, take(one))).equals("import-failed") && !part.exists(), "a removed file was unpacked");
        require(tree(fresh).isEmpty(), "a failed import left " + tree(fresh).keySet());
        System.out.println("SavesTransferTest: the picked backup stays until the end, " + files.length() + " files in the finished ZIP and nothing private");
    }
}
