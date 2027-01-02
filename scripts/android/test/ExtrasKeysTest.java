package xyz.pocketui.app;

/** Android extras on a plain JVM (scripts/android/test/java-reader-rule.sh): PadChord, PadMenu and EmulatorKeys. */
public final class ExtrasKeysTest {
    private static void check(boolean ok, String what) {
        if (!ok) throw new AssertionError(what);
    }

    public static void main(String[] args) {
        int D = PadChord.ACTION_DOWN, U = PadChord.ACTION_UP, P1 = 7, P2 = 9;

        // HOME and the pad's HOME/MODE open the menu; the emulator never sees either half.
        for (int home : new int[]{PadChord.HOME, PadChord.MODE}) {
            PadChord c = new PadChord();
            check(c.key(P1, home, D, 0) == PadChord.OPEN, "HOME press opens: " + home);
            check(c.key(P1, home, D, 1) == PadChord.KEEP, "a held HOME repeats, kept: " + home);
            check(c.key(P1, home, U, 0) == PadChord.KEEP, "HOME release stays ours: " + home);
            check(c.key(P1, home, U, 0) == PadChord.PASS, "a second release is not ours: " + home);
        }

        // SELECT + START: SELECT goes on, START opens and both its halves are ours; START alone is the game's.
        PadChord c = new PadChord();
        check(c.key(P1, PadChord.START, D, 0) == PadChord.PASS, "START alone plays");
        check(c.key(P1, PadChord.START, U, 0) == PadChord.PASS, "START alone plays (release)");
        check(c.key(P1, PadChord.SELECT, D, 0) == PadChord.PASS, "SELECT reaches the game");
        check(c.key(P2, PadChord.START, D, 0) == PadChord.PASS, "another pad's START with this pad's SELECT is the game's");
        check(c.key(P2, PadChord.START, U, 0) == PadChord.PASS, "(its release)");
        check(c.key(P1, PadChord.START, D, 0) == PadChord.OPEN, "SELECT held, START opens");
        // The menu is open now: SELECT's release belongs to the emulator, which saw it go down (it stayed held).
        check(!c.menuKey(P1, PadChord.SELECT, U), "SELECT's release goes on to the game while the menu is open");
        check(c.menuKey(P1, PadChord.START, U), "START's release is the menu's");
        check(c.menuKey(P1, PadChord.BUTTON_A, D), "A is the menu's");
        check(c.key(P1, PadChord.BUTTON_A, U, 0) == PadChord.KEEP, "A that closed the menu: its release is ours");
        check(c.key(P1, PadChord.BUTTON_A, D, 0) == PadChord.PASS, "the next A is the game's");
        check(c.key(P1, PadChord.START, D, 0) == PadChord.PASS, "after SELECT went, START is the game's again");
        check(c.key(P1, PadChord.START, U, 0) == PadChord.PASS, "(its release)");
        // A key held into the menu: its repeats stay with the menu, its release goes to the game.
        c = new PadChord();
        check(c.key(P1, PadChord.DPAD_DOWN, D, 0) == PadChord.PASS, "the game's D-pad");
        c.key(P1, PadChord.HOME, D, 0);
        check(c.menuKey(P1, PadChord.DPAD_DOWN, D), "a repeat of the held key stays out of the game");
        check(!c.menuKey(P1, PadChord.DPAD_DOWN, U), "its release reaches the game");
        c.reset();
        check(c.key(P1, PadChord.HOME, U, 0) == PadChord.PASS, "reset forgets the held keys");

        // The menu takes the focus only once nothing the emulator saw go down is held (SELECT's release reaches its window).
        c = new PadChord();
        c.key(P1, PadChord.SELECT, D, 0);
        check(c.heldByGame(), "SELECT down in the game");
        check(c.key(P1, PadChord.START, D, 0) == PadChord.OPEN, "SELECT + START opens");
        check(c.heldByGame(), "the menu waits with the focus while SELECT is down");
        check(c.menuKey(P1, PadChord.START, U), "START's release is the menu's");
        check(c.heldByGame(), "still waiting: SELECT is down");
        check(!c.menuKey(P1, PadChord.SELECT, U), "SELECT's release goes to the game");
        check(!c.heldByGame(), "now the menu may take the focus");
        c = new PadChord();
        c.key(P1, PadChord.MODE, D, 0);
        check(!c.heldByGame(), "HOME/MODE: the focus at once");

        // Hardware centre key (Retroid Pocket Classic, Anbernic RG Rotate): opens pause only on profiles that have one.
        check(HandheldProfile.hasCentrePauseKey("Anbernic", "RG Rotate", "rgrotate"), "RG Rotate has centre pause key");
        check(HandheldProfile.hasCentrePauseKey("Retroid", "Retroid Pocket Classic", "rp_classic"), "Retroid Classic has centre pause key");
        check(HandheldProfile.hasCentrePauseKey("Retroid", "Retroid Pocket Classic 6", ""), "Retroid Classic 6 has centre pause key");
        check(!HandheldProfile.hasCentrePauseKey("Retroid", "Retroid Pocket Duo", ""), "Retroid Duo does not use centre pause key");
        check(!HandheldProfile.hasCentrePauseKey("Anbernic", "RG556", ""), "RG556 does not use centre pause key");
        check(!HandheldProfile.hasCentrePauseKey("Google", "Pixel 9", ""), "unknown device does not use centre pause key");
        check(HandheldProfile.isKnownDualScreen("Retroid", "Retroid Pocket Duo", ""), "Retroid Duo is dual screen");
        check(!HandheldProfile.isKnownDualScreen("Anbernic", "RG Rotate", ""), "RG Rotate is single screen");
        check(HandheldProfile.isSquarePanel(720, 720) && !HandheldProfile.isSquarePanel(1240, 1080), "square panel rule");
        for (int centreKey : new int[]{PadChord.MENU, PadChord.FUNCTION, PadChord.ASSIST}) {
            PadChord plain = new PadChord(false);
            check(plain.key(P1, centreKey, D, 0) == PadChord.PASS, "standard handheld leaves centre key alone: " + centreKey);
            check(plain.key(P1, centreKey, U, 0) == PadChord.PASS, "standard handheld release passes: " + centreKey);
            PadChord withCentre = new PadChord(true);
            check(withCentre.key(P1, centreKey, D, 0) == PadChord.OPEN, "centre key opens pause on Classic/Rotate: " + centreKey);
            check(withCentre.key(P1, centreKey, U, 0) == PadChord.KEEP, "centre key release stays ours: " + centreKey);
            check(new PadMenu(true).press(centreKey) == PadMenu.CLOSE, "centre key closes overlay menu: " + centreKey);
        }

        // A delayed press goes out only into the same game in the same moment.
        PressGate g = new PressGate();
        g.window("org.ppsspp.ppsspp");
        int t = g.now();
        check(g.mayPress(t, "org.ppsspp.ppsspp", "org.ppsspp.ppsspp"), "nothing changed: the press goes out");
        g.window("org.ppsspp.ppsspp");
        check(g.mayPress(t, "org.ppsspp.ppsspp", "org.ppsspp.ppsspp"), "the emulator's own windows (its mapping page) don't stop it");
        check(!g.mayPress(t, "org.ppsspp.ppsspp", ""), "the game ended (the shelf came back): no press");
        check(!g.mayPress(t, "org.ppsspp.ppsspp", "org.dolphinemu.dolphinemu"), "another game: no press");
        g.window("xyz.pocketui.app");
        check(!g.mayPress(t, "org.ppsspp.ppsspp", "org.ppsspp.ppsspp"), "our shelf in front: no press");
        g.window("org.ppsspp.ppsspp");
        check(!g.mayPress(t, "org.ppsspp.ppsspp", "org.ppsspp.ppsspp"), "away and back (A, B, A): the old press stays dropped");
        t = g.now();
        g.window("com.android.systemui");
        check(!g.mayPress(t, "org.ppsspp.ppsspp", "org.ppsspp.ppsspp"), "Android's panel in front: no press");
        g.window("org.ppsspp.ppsspp");
        t = g.now();
        g.move();
        check(!g.mayPress(t, "org.ppsspp.ppsspp", "org.ppsspp.ppsspp"), "a new menu opened meanwhile: no press");
        check(!new PressGate().mayPress(0, "org.ppsspp.ppsspp", "org.ppsspp.ppsspp"), "no window seen yet: no press");

        // RG556, 03.12.2026: the Control Center (com.anbernic.control) puts a not-focusable overlay up right after an emulator
        // starts. It counted as the app in front: HOME and SELECT + START opened nothing, and no Save went out after it.
        String nx = "xyz.aethersx2.android", cc = "com.anbernic.control";
        for (String emu : new String[]{nx, "com.armsx2", "org.dolphinemu.dolphinemu"}) {
            FrontApp f = new FrontApp();
            g = new PressGate();
            check(f.window(emu, true, g) == (FrontApp.CHANGED | FrontApp.STALE), "the emulator's activity comes in front: " + emu);
            check(f.armed(emu, true), "our game in it: armed");
            check(f.window(cc, false, g) == FrontApp.STALE, "the Control Center's overlay: no new app in front");
            check(f.get().equals(emu) && f.armed(emu, true), "the menu stays armed over " + emu);
            t = g.now();
            check(g.mayPress(t, emu, emu), "a Save after the overlay goes out into " + emu);
            f.window(cc, false, g);
            check(!g.mayPress(t, emu, emu), "an overlay coming up while a press is on its way stops it");
            t = g.now();
            check(f.window(emu, false, g) == 0 && g.mayPress(t, emu, emu), "the emulator's own popup changes nothing");
            check(f.window("com.example.other", true, g) == (FrontApp.CHANGED | FrontApp.STALE) && !f.armed(emu, true), "another app's activity: not armed");
            check(!g.mayPress(t, emu, emu), "and no press");
            check(f.window(emu, true, g) == (FrontApp.CHANGED | FrontApp.STALE) && f.armed(emu, true), "back in the emulator: armed again");
        }
        FrontApp f = new FrontApp();
        check(f.window(cc, false, new PressGate()) == FrontApp.STALE && f.get().isEmpty() && !f.armed("", true), "an overlay alone is no app in front");
        check(f.window(nx, true, new PressGate()) != 0 && !f.armed(nx, false), "an app PadWatch doesn't watch: not armed");
        check(!f.armed("org.ppsspp.ppsspp", true), "another game than the one in front: not armed");

        // The menu: without key presses only what Android can do; with them save, load and the Teach rows. No Save and quit.
        PadMenu m = new PadMenu(false);
        check(java.util.Arrays.equals(m.rows, new int[]{PadMenu.CONTINUE, PadMenu.SHELF, PadMenu.EMULATOR_MENU}), "no keys: three rows");
        m = new PadMenu(true);
        check(contains(m.rows, PadMenu.SAVE) && contains(m.rows, PadMenu.LOAD) && contains(m.rows, PadMenu.TEACH_SAVE), "keys: save, load, teach");
        check(m.press(PadChord.DPAD_UP) == PadMenu.NOTHING && m.row() == PadMenu.TEACH_LOAD, "Up from the top wraps");
        check(m.press(PadChord.DPAD_DOWN) == PadMenu.NOTHING && m.row() == PadMenu.CONTINUE, "Down from the end wraps");
        m.press(PadChord.DPAD_DOWN);
        check(m.press(PadChord.BUTTON_A) == PadMenu.SAVE, "A carries out Save state");
        for (int close : new int[]{PadChord.BUTTON_B, PadChord.BACK, PadChord.HOME, PadChord.MODE, PadChord.START})
            check(m.press(close) == PadMenu.CLOSE, "closes: " + close);
        for (int row : m.rows) check(!PadMenu.label(row).isEmpty(), "every row has a line: " + row);
        // Emulator's own menu: its BACK waits like Save/Load until our focused overlay is gone (Mini V2, Android 13, Dolphin:
        // the BACK sent at once landed in the overlay that was being removed, Dolphin's menu never opened).
        check(PadMenu.waitMs(PadMenu.EMULATOR_MENU) > 0 && PadMenu.waitMs(PadMenu.EMULATOR_MENU) >= PadMenu.waitMs(PadMenu.SAVE),
            "Emulator's own menu: BACK waits until our overlay is gone");
        check(PadMenu.waitMs(PadMenu.SHELF) == 0 && PadMenu.waitMs(PadMenu.CONTINUE) == 0, "Continue and the shelf: at once");
        check(PadMenu.waitMs(PadMenu.TEACH_SAVE) > PadMenu.waitMs(PadMenu.SAVE), "Teach waits for the mapping page");
        // PadWatch itself (the constant alone stays green if PadWatch went back to the BACK at once or dropped the
        // gate): its Emulator's own menu row waits `waitMs` and goes through the same checks as a key press before BACK.
        try {
            String w = new String(java.nio.file.Files.readAllBytes(java.nio.file.Paths.get("android/java/xyz/pocketui/app/PadWatch.java")), "UTF-8");
            int row = w.indexOf("case PadMenu.EMULATOR_MENU:");
            check(row >= 0 && w.substring(row, w.indexOf('\n', row)).contains("later(wait, () -> emulatorMenu("),
                "PadWatch: Emulator's own menu waits, then emulatorMenu");
            int fn = w.indexOf("private void emulatorMenu(");
            int back = fn < 0 ? -1 : w.indexOf("performGlobalAction(GLOBAL_ACTION_BACK)", fn);
            String body = back < 0 ? "" : w.substring(fn, back);
            check(body.contains("gate.mayPress(") && body.contains("gen != action.get()") && body.contains("menu != null")
                && body.contains("Extras.playingLaunch("), "PadWatch: BACK only after the same gate as a key press");
            check(w.indexOf("performGlobalAction(GLOBAL_ACTION_BACK)") == back, "PadWatch: no other BACK than emulatorMenu's");
        } catch (java.io.IOException e) { check(false, "PadWatch.java readable: " + e); }

        // "Play" on the game still running in Dolphin (after Back to the shelf; Mini V2 29.11.2026): CLEAR_TOP put Dolphin's
        // game list over the running game. The same game in Dolphin starts without it (Android brings the task to the front);
        // another game, no note, a note of an earlier boot, or an app not checked that way keeps it.
        int start = 0x10000000 | RunningGame.CLEAR_TOP | 0x1;
        String dol = "org.dolphinemu.dolphinemu", gc = "/sdcard/ROMs/gc/Mario Kart.iso", melee = "/sdcard/ROMs/gc/Melee.iso", boot = "7";
        String a1 = RunningGame.after("", dol, gc, boot);
        check(RunningGame.flags(start, a1, dol, gc, boot) == (start & ~RunningGame.CLEAR_TOP),
            "the game still running in Dolphin comes to the front (only CLEAR_TOP goes)");
        check(RunningGame.after(a1, dol, gc, boot).equals(a1), "the same game again: its note stays");
        check(RunningGame.flags(start, a1, dol, melee, boot) == start, "another game: CLEAR_TOP stays");
        check(RunningGame.flags(start, "", dol, gc, boot) == start, "no note: CLEAR_TOP stays");
        check(RunningGame.flags(start, a1, dol, gc, "8") == start, "a note of an earlier boot: CLEAR_TOP stays (no game runs after a restart)");
        check(RunningGame.flags(start, RunningGame.after("", dol, gc, "-1"), dol, gc, "-1") == start, "no boot count: CLEAR_TOP stays");
        check(RunningGame.flags(start, RunningGame.after("", "com.retroarch.aarch64", gc, boot), "com.retroarch.aarch64", gc, boot) == start,
            "an app not checked on a device keeps CLEAR_TOP");
        // A runs, B is started (Dolphin ignores it), then B again and again: never taken for B running.
        String n = a1;
        for (int i = 0; i < 3; i++) {
            check(RunningGame.flags(start, n, dol, melee, boot) == start, "B while A may run, start " + (i + 1) + ": CLEAR_TOP stays");
            n = RunningGame.after(n, dol, melee, boot);
            check(n.equals(RunningGame.kept(RunningGame.UNKNOWN, boot)), "after B: not known which game runs (" + i + ")");
        }
        check(RunningGame.flags(start, n, dol, gc, boot) == start && RunningGame.after(n, dol, gc, boot).equals(n),
            "unknown: A again is no resume either, and it stays unknown this boot");
        String b1 = RunningGame.after(n, dol, melee, "8");
        check(b1.equals(RunningGame.kept(RunningGame.note(dol, melee), "8")) && RunningGame.flags(start, b1, dol, melee, "8") == (start & ~RunningGame.CLEAR_TOP),
            "after a restart the first start is known again");
        try {
            String a = new String(java.nio.file.Files.readAllBytes(java.nio.file.Paths.get("android/java/xyz/pocketui/app/PocketBase.java")), "UTF-8");
            int fn = a.indexOf("public String launchApp(String attempt,String path,");
            String body = fn < 0 ? "" : a.substring(fn, a.indexOf("\n    }\n", fn));
            check(body.contains("RunningGame.flags(intent.getFlags(),before,app,path0,boot)") && body.contains("game=RunningGame.after(before,app,path0,boot)")
                && body.contains("Settings.Global.BOOT_COUNT"),
                "launchApp: flags and the kept note come from RunningGame with the boot (LaunchAttemptsTest: kept after the start)");
        } catch (java.io.IOException e) { check(false, "PocketBase.java readable: " + e); }

        // Root removed after "Check root" said yes: a su that can't start forgets the yes; a refusal or a failing command keeps it.
        check(RootMark.after("yes", null).isEmpty(), "su gone: root is asked again");
        check(RootMark.after("yes", "exit=1").equals("yes"), "a failing command says nothing about root");
        check(RootMark.after("no", null).equals("no") && RootMark.after("", null).isEmpty(), "no or not asked stay as they are");

        // RetroArch from the Play Store (SAF mode, 2026) can't open a game by path: the shelf says so instead of a black screen.
        // A sideloaded 1.22.2 (Mini V2, Android 13: target 28, storage granted) must still start.
        check(FileAccess.readsPaths(33, 28, true, FileAccess.DEFAULT, false), "a legacy RetroArch with the storage permission reads paths");
        check(!FileAccess.readsPaths(33, 34, true, FileAccess.DEFAULT, false), "a RetroArch targeting 34 without All files access does not");
        check(FileAccess.readsPaths(33, 34, false, FileAccess.ALLOWED, false), "All files access reads paths");
        check(FileAccess.readsPaths(33, 34, false, FileAccess.DEFAULT, true), "All files access by permission (op at default) reads paths");
        check(!FileAccess.readsPaths(33, 28, false, FileAccess.DEFAULT, false), "no storage permission, no All files access: no");
        check(FileAccess.readsPaths(28, 34, true, -1, false), "before Android 10 the permission is enough");
        check(FileAccess.readsPaths(29, 34, true, -1, false), "Android 10 still honours legacy storage for any target");
        check(!FileAccess.onlyInSettings(false, false), "the storage question not asked yet: Android shows it");
        check(!FileAccess.onlyInSettings(true, true), "denied once: Android asks again");
        check(FileAccess.onlyInSettings(true, false), "Don't ask again: A opens the app's settings, not a question nobody sees");
        // NetherSX2/DuckStation's bootPath: the game's path in shared storage when the app reads paths, our URI else (RG556 02.12.).
        String uri = "content://xyz.pocketui.app.roms/storage/emulated/0/ROMs/ps2/A.chd";
        check(FileAccess.bootValue("/storage/emulated/0/ROMs/ps2/A.chd", uri, true).equals("/storage/emulated/0/ROMs/ps2/A.chd"), "shared storage + All files access: the path");
        check(FileAccess.bootValue("/storage/1234-ABCD/ps2/A.chd", uri, true).startsWith("/storage/1234-ABCD"), "an SD card in shared storage: the path");
        check(FileAccess.bootValue("/storage/emulated/0/ROMs/ps2/A.chd", uri, false).equals(uri), "the app can't read paths: the URI");
        check(FileAccess.bootValue("/data/user/0/xyz.pocketui.app/files/A.chd", uri, true).equals(uri), "our own files: the URI");
        check(FileAccess.bootValue(null, uri, true).equals(uri), "no path: the URI");
        // The memory cards Android reports (PocketBase.removableVolumes): its own folder first, then the app's folder on the
        // card, then the uuid; each card once.
        String app = "xyz.pocketui.app", onCard = "/storage/1234-ABCD/Android/data/" + app + "/files";
        java.util.List<String> none = java.util.Collections.emptyList(), unnamed = java.util.Collections.singletonList(null);
        check("/storage/1234-ABCD".equals(FileAccess.volumeRoot(onCard, app)), "the card above the app's own folder");
        check(FileAccess.volumeRoot("/storage/1234-ABCD/Android/data/other.app/files", app) == null, "another app's folder names no card");
        check(FileAccess.volumeRoot("/Android/data/" + app + "/files", app) == null && FileAccess.volumeRoot(null, app) == null, "no root, no card");
        check(FileAccess.removableRoots(java.util.Arrays.asList("/storage/1234-ABCD"), java.util.Arrays.asList("1234-ABCD"), java.util.Arrays.asList(onCard), app)
            .equals(java.util.Arrays.asList("/storage/1234-ABCD")), "one card named three ways is one card");
        check(FileAccess.removableRoots(java.util.Arrays.asList("/mnt/media_rw/SDCARD1"), java.util.Arrays.asList("1234-ABCD"), none, app)
            .equals(java.util.Arrays.asList("/mnt/media_rw/SDCARD1")), "the folder Android names wins over the uuid");
        check(FileAccess.removableRoots(unnamed, unnamed, java.util.Arrays.asList("/storage/SDCARD1/Android/data/" + app + "/files"), app)
            .equals(java.util.Arrays.asList("/storage/SDCARD1")), "Android 8 to 10: the card above the app's own folder, whatever its name");
        check(FileAccess.removableRoots(unnamed, java.util.Arrays.asList("1234-ABCD"), none, app)
            .equals(java.util.Arrays.asList("/storage/1234-ABCD")), "only a uuid: the card under /storage");
        check(FileAccess.removableRoots(unnamed, java.util.Arrays.asList("../data"), java.util.Arrays.asList("/storage/a\nb/Android/data/" + app + "/files"), app).isEmpty(), "no path in a uuid, no line break in a path");
        check(FileAccess.removableRoots(none, none, none, app).isEmpty(), "no card: nothing");
        // Which apps get the path: NetherSX2 always; DuckStation for a game of several files, which it can't put together from a
        // content URI (a .cue finds no .bin beside the URI's name). Single files keep the URI as before.
        String ds = FileAccess.DUCKSTATION, cue = "/storage/emulated/0/ROMs/psx/Disc Game (USA).cue";
        check(FileAccess.wantsPath(ds, cue), "DuckStation + .cue: the path");
        check(FileAccess.wantsPath(ds, "/storage/emulated/0/ROMs/psx/Two Discs (USA).m3u"), "DuckStation + .m3u: the path");
        check(FileAccess.wantsPath(ds, "/storage/1234-ABCD/psx/OLD NAME.CUE"), "upper-case .CUE on a card: the path");
        check(FileAccess.wantsPath(ds, "/storage/emulated/0/ROMs/psx/Game.ccd"), "DuckStation + .ccd (its .img/.sub beside it): the path");
        check(!FileAccess.wantsPath(ds, "/storage/emulated/0/ROMs/psx/Game.chd"), "DuckStation + .chd: the URI as always");
        check(!FileAccess.wantsPath(ds, "/storage/emulated/0/ROMs/psx/Game.pbp"), "DuckStation + .pbp: the URI as always");
        check(!FileAccess.wantsPath(ds, "/storage/emulated/0/ROMs/psx.cue/Game.bin"), "a folder named .cue doesn't count");
        check(FileAccess.wantsPath("xyz.aethersx2.android", "/storage/emulated/0/ROMs/ps2/A.chd"), "NetherSX2: the path for every game");
        check(!FileAccess.wantsPath("org.dolphinemu.dolphinemu", "/storage/emulated/0/ROMs/gc/A.m3u"), "Dolphin: the URI");
        check(!FileAccess.wantsPath(null, cue), "no app: the URI");
        check(FileAccess.wantsPath("xyz.nethersx2.android", "/storage/emulated/0/ROMs/ps2/A.chd"), "NetherSX2's own package: the path");
        check(FileAccess.shownName("xyz.aethersx2.android", "AetherSX2").equals("NetherSX2 / AetherSX2"), "the patched app's label names NetherSX2 too");
        check(FileAccess.shownName("xyz.nethersx2.android", "NetherSX2").equals("NetherSX2"), "a label of its own stays");
        check(FileAccess.shownName("com.armsx2", "ARMSX2").equals("ARMSX2"), "other apps keep theirs");
        for (String pkg : new String[]{"me.magnum.melondualds", "me.magnum.melondualds.nightly", "me.magnum.melondualds.playstore"}) {
            check(FileAccess.shownName(pkg, pkg).equals("WatermelonDS"), pkg + ": raw package becomes WatermelonDS");
            check(FileAccess.shownName(pkg, "melonDS").equals("WatermelonDS"), pkg + ": inherited melonDS label becomes WatermelonDS");
            check(FileAccess.shownName(pkg, "melonDualDS").equals("WatermelonDS"), pkg + ": melonDualDS label becomes WatermelonDS");
            check(FileAccess.shownName(pkg, "WatermelonDS").equals("WatermelonDS"), pkg + ": WatermelonDS label stays");
            check(FileAccess.shownName(pkg, "").equals("WatermelonDS"), pkg + ": empty label becomes WatermelonDS");
            check(EmulatorKeys.watched(pkg), pkg + ": watched by pause menu");
        }
        String[][] n64Apps = {
            {"io.github.gopher64.gopher64", "Gopher64"},
            {"com.joeysretro.joey64", "Joey64"},
            {"org.mupen64plusae.v3.fzurita.pro", "M64Plus FZ Pro"},
            {"org.mupen64plusae.v3.fzurita", "M64Plus FZ"},
            {"org.mupen64plusae.v3.alpha", "M64Plus FZ"},
        };
        for (String[] entry : n64Apps) {
            String pkg = entry[0], label = entry[1];
            check(FileAccess.shownName(pkg, pkg).equals(label), pkg + ": raw package becomes " + label);
            check(FileAccess.shownName(pkg, "").equals(label), pkg + ": empty label becomes " + label);
            check(FileAccess.shownName(pkg, label).equals(label), pkg + ": explicit label stays");
            check(!FileAccess.wantsPath(pkg, "/storage/emulated/0/ROMs/n64/Super Mario 64.z64"), pkg + ": uses content URI");
            check(EmulatorKeys.watched(pkg), pkg + ": watched by pause menu");
        }
        check(FileAccess.readsPathsSurely(33, false, FileAccess.ALLOWED, false), "All files access: surely");
        check(FileAccess.readsPathsSurely(33, false, FileAccess.DEFAULT, true), "All files access by permission: surely");
        check(!FileAccess.readsPathsSurely(29, true, -1, false), "Android 10 legacy storage is a guess: not surely");
        check(!FileAccess.readsPathsSurely(33, true, FileAccess.DEFAULT, false), "the storage permission alone: not surely");
        check(FileAccess.readsPathsSurely(28, true, -1, false), "before scoped storage the permission reads paths");

        // Keys: F2/F4 for all, keys.txt changes them.
        EmulatorKeys k = EmulatorKeys.of("org.ppsspp.ppsspp", null);
        check(k.save.equals("F2") && k.load.equals("F4"), "F2/F4");
        check(EmulatorKeys.code("F2") == 132 && EmulatorKeys.code("F4") == 134 && EmulatorKeys.code("F12") == 142, "F-key codes");
        check(EmulatorKeys.code("F13") == 0 && EmulatorKeys.code("x") == 0 && EmulatorKeys.code("-") == 0, "no other keys");
        k = EmulatorKeys.of("org.dolphinemu.dolphinemu", "org.dolphinemu.dolphinemu F5 F7\n");
        check(k.save.equals("F5") && k.load.equals("F7"), "keys.txt names other keys");
        check(EmulatorKeys.of("org.dolphinemu.dolphinemu", "org.dolphinemu.dolphinemu F99 F4\n").save.equals("F2"), "a bad line is left out");
        check(EmulatorKeys.watched("org.ppsspp.ppsspp") && !EmulatorKeys.watched("com.android.chrome"), "only emulator apps");

        targetKey();
        launchNoteAndSlot();
        switchJournal();

        // A key meant for an emulator that lands in pocket-ui's own window instead does nothing there.
        for (int code = EmulatorKeys.KEYCODE_F1; code <= EmulatorKeys.KEYCODE_F1 + 11; code++) {
            check(EmulatorKeys.strayEmulatorKey(code, -1), "an injected F" + (code - EmulatorKeys.KEYCODE_F1 + 1) + " is dropped");
            check(!EmulatorKeys.strayEmulatorKey(code, 4), "a real keyboard's F-key still works");
        }
        check(!EmulatorKeys.strayEmulatorKey(PadChord.BUTTON_A, -1) && !EmulatorKeys.strayEmulatorKey(143, -1) && !EmulatorKeys.strayEmulatorKey(130, -1), "only F1 to F12");
        check(EmulatorKeys.strayEmulatorKey(EmulatorKeys.code(EmulatorKeys.of("org.ppsspp.ppsspp", null).save), -1), "the save key we press is one of them");
        System.out.println("PASS: extras pad chord, pause menu rows, emulator keys, key presses bound to the emulator");
    }

    /** A clock that moves only when the code under test sleeps, and can write a file at a moment. */
    private static final class FakeClock implements TargetKey.Clock {
        long t = 1_000_000;
        Runnable at;
        long when = Long.MAX_VALUE;
        @Override public long now() { return t; }
        @Override public void sleep(long ms) {
            t += ms;
            if (at != null && t >= when) { Runnable r = at; at = null; r.run(); }
        }
    }

    /** Writes `name` in `dir` with `bytes` bytes and the modification time `at` (ms). */
    private static void file(java.io.File dir, String name, int bytes, long at) {
        try {
            java.io.File f = new java.io.File(dir, name);
            java.nio.file.Files.write(f.toPath(), new byte[bytes]);
            check(f.setLastModified(at), "time of " + name);
        } catch (java.io.IOException e) { throw new RuntimeException(e); }
    }

    /**
     * An Android 13 input service as AOSP has it (b/228161340): a targeted key whose target is not in focus is delivered anyway,
     * to whatever window has the focus ("Falling back to injecting into all windows"). Records who got each key.
     */
    private static final class Android13 implements TargetKey.Injector, TargetKey.Focus {
        int focused;
        int switchTo = -1;
        final java.util.List<Integer> got = new java.util.ArrayList<>();
        Android13(int focused) { this.focused = focused; }
        @Override public boolean inject(int action) {
            got.add(focused);
            if (switchTo >= 0) { focused = switchTo; switchTo = -1; }
            return true;
        }
        @Override public int uid() { return focused; }
    }

    /**
     * TargetKey (reviews of 6aaab4b7c and 82c82f0ba): on Android 14+ Android binds the key to the emulator's uid; on 13
     * its fallback would deliver to any window, so the dispatcher's focus is checked before and after the down; "Saved" only
     * for a state file that is new or changed since just before the down and stopped growing.
     */
    private static void targetKey() {
        final int EMU = 10208, SHELF = 10210, SYSTEM_UI = 10107;
        String[] none = new String[0];
        try {
            // Android 13: another window in front -> the fallback would hand it the key, so nothing is injected at all.
            Android13 a13 = new Android13(SHELF);
            String r = TargetKey.run(a13, a13, EMU, new FakeClock(), 2000, 0, "-", none);
            check(r.equals("missed") && a13.got.isEmpty(), "Android 13, shelf in front: never injected: " + r + " " + a13.got);
            a13 = new Android13(SYSTEM_UI);
            check(TargetKey.run(a13, a13, EMU, new FakeClock(), 2000, 0, "-", none).equals("missed") && a13.got.isEmpty(), "13: shade in front");
            a13 = new Android13(-1);
            check(TargetKey.run(a13, a13, EMU, new FakeClock(), 2000, 0, "-", none).equals("missed") && a13.got.isEmpty(), "13: focus unclear");
            // The emulator in front: down and up both reach it.
            a13 = new Android13(EMU);
            r = TargetKey.run(a13, a13, EMU, new FakeClock(), 2000, 0, "-", none);
            check(r.equals("sent") && a13.got.equals(java.util.Arrays.asList(EMU, EMU)), "13, emulator in front: " + r + " " + a13.got);
            // The focus moves away just as the key goes down: "unsure" (the fallback may have sent it on), and no up after it.
            a13 = new Android13(EMU);
            a13.switchTo = SHELF;
            r = TargetKey.run(a13, a13, EMU, new FakeClock(), 2000, 0, "-", none);
            check(r.equals("unsure") && a13.got.size() == 1, "13, focus moved during the down: " + r + " " + a13.got);

            // Android 14+: Android binds it; a mismatch throws (directly or wrapped by reflection) -> missed, no up.
            java.util.List<Integer> sent = new java.util.ArrayList<>();
            r = TargetKey.run(a -> { sent.add(a); throw new IllegalArgumentException("not directed at a window owned by uid"); }, null, EMU, new FakeClock(), 2000, 0, "-", none);
            check(r.equals("missed") && sent.equals(java.util.Arrays.asList(0)), "14: mismatch: " + r + " " + sent);
            r = TargetKey.run(a -> { throw new java.lang.reflect.InvocationTargetException(new IllegalArgumentException("mismatch")); }, null, EMU, new FakeClock(), 2000, 0, "-", none);
            check(r.equals("missed"), "14: mismatch through reflection: " + r);
            // false is a timeout or failure inside Android, not proof that nothing arrived.
            sent.clear();
            r = TargetKey.run(a -> { sent.add(a); return false; }, null, EMU, new FakeClock(), 2000, 0, "-", none);
            check(r.equals("unsure") && sent.size() == 1, "14: down false is unsure: " + r);
            r = TargetKey.run(a -> { if (a == 1) throw new IllegalStateException("up"); return true; }, null, EMU, new FakeClock(), 2000, 0, "-", none);
            check(r.equals("sent up-dropped"), "a refused up is told apart: " + r);
            // The focus look itself took past the deadline (a slow dump): still no down.
            final FakeClock slow = new FakeClock();
            sent.clear();
            r = TargetKey.run(a -> { sent.add(a); return true; }, () -> { slow.t += 3000; return EMU; }, EMU, slow, 2000, 0, "-", none);
            check(r.equals("late") && sent.isEmpty(), "a focus look past the deadline: " + r);
            // Documented rest risk on Android 13 (ANDROID-EXTRAS.md): the focus goes A -> B -> A between the
            // looks, Android's fallback hands the down to B, and both looks saw A. The program cannot tell; pocket-ui's own
            // windows drop such a key (strayEmulatorKey), other apps may not. Pinned here so a change of it is seen.
            final int[] looks = {0};
            final java.util.List<Integer> to = new java.util.ArrayList<>();
            r = TargetKey.run(a -> { to.add(a == 0 ? SHELF : EMU); return true; }, () -> { looks[0]++; return EMU; }, EMU, new FakeClock(), 2000, 0, "-", none);
            check(r.equals("sent") && to.get(0) == SHELF && looks[0] >= 2, "A->B->A on Android 13 is not seen: " + r + " " + to);
            // The press went stale (a new menu, window or game start removed its token): nothing is injected, also when that
            // happens only during the focus look right before the down.
            sent.clear();
            r = TargetKey.run(a -> { sent.add(a); return true; }, null, () -> false, EMU, new FakeClock(), 2000, 0, null);
            check(r.equals("cancelled") && sent.isEmpty(), "a removed token: " + r);
            final boolean[] wanted = {true};
            r = TargetKey.run(a -> { sent.add(a); return true; }, () -> { wanted[0] = false; return EMU; }, () -> wanted[0], EMU, new FakeClock(), 2000, 0, null);
            check(r.equals("cancelled") && sent.isEmpty(), "a token removed during the focus look: " + r);
            check(TargetKey.outcome("pocket-targetkey a1 cancelled\nexit=0", "a1").equals("missed"), "cancelled = nothing pressed");
            // A slow token look that ends past the deadline: still no down.
            final FakeClock slowToken = new FakeClock();
            sent.clear();
            r = TargetKey.run(a -> { sent.add(a); return true; }, null, () -> { slowToken.t += 3000; return true; }, EMU, slowToken, 2000, 0, null);
            check(r.equals("late") && sent.isEmpty(), "a token look past the deadline: " + r);

            // "Saved" counts complete scans in a row; an incomplete one starts over (deterministic, no file system).
            java.util.Map<String, long[]> none0 = new java.util.HashMap<>(), hit = new java.util.HashMap<>();
            hit.put("/s/A.ppst", new long[]{5000, 7});
            final TargetKey.Snapshot empty = new TargetKey.Snapshot(none0, true), seen = new TargetKey.Snapshot(hit, true),
                gapScan = new TargetKey.Snapshot(new java.util.HashMap<>(hit), false);
            final java.util.List<TargetKey.Snapshot> plan = new java.util.ArrayList<>(java.util.Arrays.asList(empty, seen, seen, gapScan, seen, seen, seen));
            final int[] scans = {0};
            TargetKey.Scan scripted = () -> { scans[0]++; return plan.size() > 1 ? plan.remove(0) : plan.get(0); };
            r = TargetKey.run(a -> true, null, () -> true, EMU, new FakeClock(), 2000, 4000, scripted);
            check(r.equals("saved") && scans[0] == 7, "two looks, a gap, then three looks in a row: " + r + " after " + scans[0]);
            plan.clear();
            plan.addAll(java.util.Arrays.asList(empty, seen, seen, gapScan, seen, seen, gapScan));
            scans[0] = 0;
            r = TargetKey.run(a -> true, null, () -> true, EMU, new FakeClock(), 2000, 1500, scripted);
            check(r.equals("sent"), "never three complete looks in a row: " + r);
            plan.clear();
            plan.addAll(java.util.Arrays.asList(new TargetKey.Snapshot(none0, false), seen));
            check(TargetKey.run(a -> true, null, () -> true, EMU, new FakeClock(), 2000, 1500, scripted).equals("sent snapshot-incomplete"), "an incomplete first snapshot");

            // Too late (the deadline passed while Shizuku started the program): nothing is injected.
            sent.clear();
            r = TargetKey.run(a -> { sent.add(a); return true; }, null, EMU, new FakeClock(), -1, 0, "-", none);
            check(r.equals("late") && sent.isEmpty(), "late: " + r);

            java.io.File dir = java.nio.file.Files.createTempDirectory("extras-states").toFile();
            try {
                String[] dirs = {dir.getPath(), new java.io.File(dir, "missing").getPath()};
                String pattern = EmulatorKeys.statePattern("org.ppsspp.ppsspp");
                file(dir, "ULUS10041_1.00_0.ppst", 10, 500_000);
                // A new state written 1.2 s after the down: saved once it stopped growing.
                FakeClock clock = new FakeClock();
                clock.when = clock.t + 1200;
                clock.at = () -> file(dir, "ULUS10041_1.00_1.ppst", 7, 900_000);
                r = TargetKey.run(a -> true, null, EMU, clock, 2000, 4000, pattern, dirs);
                check(r.equals("saved"), "a new state file is the proof: " + r);
                // The slot written again (same size, new time): saved too.
                clock = new FakeClock();
                clock.when = clock.t + 600;
                clock.at = () -> file(dir, "ULUS10041_1.00_1.ppst", 7, 950_000);
                check(TargetKey.run(a -> true, null, EMU, clock, 2000, 4000, pattern, dirs).equals("saved"), "an overwritten slot");
                // No new or changed state (the key not taught): only "sent", after the whole wait.
                clock = new FakeClock();
                r = TargetKey.run(a -> true, null, EMU, clock, 2000, 4000, pattern, dirs);
                check(r.equals("sent") && clock.t - 1_000_000 >= 4000, "no new file: sent: " + r);
                // Another kind of file is no proof.
                clock = new FakeClock();
                clock.when = clock.t + 300;
                clock.at = () -> file(dir, "ULUS10041_1.00_0.ppst.tmp", 3, 990_000);
                check(TargetKey.run(a -> true, null, EMU, clock, 2000, 2000, pattern, dirs).equals("sent"), "another name: sent");
                // A file still growing at every look is not finished: not "saved".
                clock = new FakeClock();
                final FakeClock grow = clock;
                final int[] size = {1};
                clock.when = clock.t + 100;
                clock.at = new Runnable() { @Override public void run() {
                    file(dir, "ULUS10041_1.00_2.ppst", size[0]++, 1_000_000 + size[0]);
                    grow.when = grow.t + 100;
                    grow.at = this;
                } };
                check(TargetKey.run(a -> true, null, EMU, clock, 2000, 1000, pattern, dirs).equals("sent"), "a growing file is no proof");
                // The down missed: no save looked for.
                check(TargetKey.run(a -> { throw new IllegalArgumentException("mismatch"); }, null, EMU, new FakeClock(), 2000, 4000, pattern, dirs).equals("missed"), "missed: no look");
                // A snapshot that could not see everything (a folder deeper than DEPTH): never "saved".
                java.io.File deep = dir;
                for (int i = 0; i < TargetKey.DEPTH + 1; i++) { deep = new java.io.File(deep, "d" + i); check(deep.mkdir(), "deep"); }
                clock = new FakeClock();
                clock.when = clock.t + 300;
                clock.at = () -> file(dir, "ULUS10041_1.00_3.ppst", 9, 1_100_000);
                r = TargetKey.run(a -> true, null, EMU, clock, 2000, 2000, pattern, dirs);
                check(r.equals("sent snapshot-incomplete"), "incomplete snapshot: " + r);
                java.nio.file.Files.walk(new java.io.File(dir, "d0").toPath()).sorted(java.util.Comparator.reverseOrder()).forEach(q -> q.toFile().delete());
                // A folder that is there but unreadable is not "missing": the snapshot is incomplete, so never "saved".
                java.io.File locked = new java.io.File(dir, "locked");
                check(locked.mkdir() && locked.setReadable(false, false) && locked.setExecutable(false, false), "a locked folder");
                if (!locked.canRead()) {
                    clock = new FakeClock();
                    clock.when = clock.t + 300;
                    clock.at = () -> file(dir, "ULUS10041_1.00_4.ppst", 9, 1_200_000);
                    r = TargetKey.run(a -> true, null, EMU, clock, 2000, 2000, pattern, new String[]{dir.getPath(), locked.getPath()});
                    check(r.equals("sent snapshot-incomplete"), "an unreadable folder: " + r);
                }
                locked.setReadable(true, false);
                locked.setExecutable(true, false);
            } finally {
                java.nio.file.Files.walk(dir.toPath()).sorted(java.util.Comparator.reverseOrder()).forEach(p -> p.toFile().delete());
            }
        } catch (Exception e) {
            throw new AssertionError("targetKey: " + e, e);
        }

        // The status line: only this press's nonce, only with exit 0, exactly once.
        String nc = "a1b2";
        check(TargetKey.outcome(null, nc).equals("missed"), "no Shizuku or root: nothing ran");
        check(TargetKey.outcome("pocket-targetkey a1b2 saved\nexit=0", nc).equals("saved"), "saved");
        check(TargetKey.outcome("W/InputManager: noise\npocket-targetkey a1b2 sent up-dropped\nexit=0", nc).equals("sent"), "sent among noise");
        check(TargetKey.outcome("pocket-targetkey a1b2 late\nexit=0", nc).equals("missed"), "late");
        check(TargetKey.outcome("pocket-targetkey a1b2 unsupported\nexit=0", nc).equals("missed"), "unsupported");
        check(TargetKey.outcome("pocket-targetkey a1b2 missed\nexit=0", nc).equals("missed"), "missed");
        check(TargetKey.outcome("pocket-targetkey a1b2 unsure\nexit=0", nc).equals("unsure"), "unsure");
        check(TargetKey.outcome("pocket-targetkey ffff saved\nexit=0", nc).equals("unsure"), "another nonce (stderr, an old run) counts for nothing");
        check(TargetKey.outcome("pocket-targetkey a1b2 saved\nexit=-1", nc).equals("unsure"), "a timeout: unsure");
        check(TargetKey.outcome("pocket-targetkey a1b2 saved\nexit=3", nc).equals("unsure"), "another exit: unsure");
        check(TargetKey.outcome("pocket-targetkey a1b2 saved\npocket-targetkey a1b2 sent\nexit=0", nc).equals("unsure"), "two lines: unsure");
        check(TargetKey.outcome("pocket-targetkey a1b2 savedx\nexit=0", nc).equals("unsure"), "an unknown status: unsure");
        check(TargetKey.outcome("pocket-targetkey a1b2 error IllegalStateException\nexit=0", nc).equals("unsure"), "an error: unsure");
        check(TargetKey.outcome("exit=-1 android.os.DeadObjectException", nc).equals("unsure"), "Shizuku died: unsure");

        // The dispatcher's focus from its dump (format of the RG556, Android 13, 27.11.2026), read strictly (the window name is the app's title, printed unescaped before the real fields).
        String tail = ", inputConfig=0x0, alpha=1.00, frame=[0,0][1920,1080], globalScale=1.000000, applicationInfo.name=ActivityRecord{1 u0 x/.Y}, applicationInfo.token=<null>, touchableRegion=[0,0][1920,1080], ownerPid=%d, ownerUid=%d, dispatchingTimeout=5000ms, hasToken=true, touchOcclusionMode=BLOCK_UNTRUSTED\n";
        String emu = "814ed11 org.ppsspp.ppsspp/org.ppsspp.ppsspp.PpssppActivity";
        java.util.function.BiFunction<String, String, String> dumpOf = (focused, windows) ->
            "  FocusedDisplayId: 0\n  FocusedApplications:\n    displayId=0, name='ActivityRecord{4524669 u0 org.ppsspp.ppsspp/.PpssppActivity} t73 d0}', dispatchingTimeout=5000ms\n"
            + "  FocusedWindows:\n" + (focused == null ? "" : "    displayId=0, name='" + focused + "'\n") + "  FocusRequests:\n"
            + "  Display: 0\n    Windows:\n"
            + "      1: name='74cca76 NavigationBar0', id=952, displayId=0" + String.format(tail, 1842, 10107) + windows;
        String dump = dumpOf.apply(emu, "      5: name='" + emu + "', id=7001, displayId=0" + String.format(tail, 17848, 10151));
        check(TargetKey.focusedUid(dump) == 10151, "the focused window's owner: " + TargetKey.focusedUid(dump));
        check(TargetKey.focusedUid(dumpOf.apply(null, "")) == -1, "no focused window");
        check(TargetKey.focusedUid(dump + "      6: name='" + emu + "', id=7002, displayId=0" + String.format(tail, 1, 10999)) == -1, "two windows of that name: unclear");
        check(TargetKey.focusedUid(dump.replace("FocusedDisplayId: 0", "FocusedDisplayId: 2")) == -1, "another display in focus");
        check(TargetKey.focusedUid(dump.replace("ownerUid=10151", "owner=10151")) == -1, "no owner in the line");
        check(TargetKey.focusedUid("") == -1 && TargetKey.focusedUid(null) == -1, "no dump");
        // A dump read only in part is no dump: a read error after a good start, or more than the limit.
        byte[] good = dump.getBytes(java.nio.charset.StandardCharsets.UTF_8);
        check(dump.equals(TargetKey.readWhole(new java.io.ByteArrayInputStream(good), TargetKey.DUMP_LIMIT)), "a whole dump is read");
        java.io.InputStream broken = new java.io.InputStream() {
            int at;
            @Override public int read() throws java.io.IOException {
                if (at >= good.length / 2) throw new java.io.IOException("pipe broke");
                return good[at++] & 0xff;
            }
        };
        check(TargetKey.readWhole(broken, TargetKey.DUMP_LIMIT) == null, "a read error after a good start: no dump");
        check(TargetKey.readWhole(new java.io.ByteArrayInputStream(good), good.length - 1) == null, "longer than the limit: no dump");
        check(TargetKey.focusedUid(TargetKey.readWhole(broken, TargetKey.DUMP_LIMIT)) == -1, "and so no uid");
        // A title that poses as the fields or as the emulator: never the emulator's uid, and unclear means -1 (no press).
        for (String title : new String[]{
            "ab12 Evil, ownerPid=1, ownerUid=10151, dispatchingTimeout=5000ms, x",
            "ab12 ownerUid=10151",
            "ab12 it's",
            "ab12 Evil', id=1, displayId=0, ownerPid=1, ownerUid=10151, dispatchingTimeout=5000ms, '",
            "ab12 two\n      9: name='x', id=1, displayId=0, ownerPid=1, ownerUid=10151, dispatchingTimeout=5000ms, hasToken=true",
        }) {
            String d = dumpOf.apply(title, "      7: name='" + title + "', id=7003, displayId=0" + String.format(tail, 666, 10666));
            check(TargetKey.focusedUid(d) == -1, "a title that could fake a field gives no uid: " + title.replace('\n', '|'));
        }
        // A plain title of another app that names the emulator: its own (real) owner, never the emulator's.
        String fake = "ab12 org.ppsspp.ppsspp/org.ppsspp.ppsspp.PpssppActivity";
        check(TargetKey.focusedUid(dumpOf.apply(fake, "      7: name='" + fake + "', id=7003, displayId=0" + String.format(tail, 666, 10666))) == 10666, "the real owner of a look-alike");

        // Who may be a target: an app's own uid of any user, never root, system, shell or "no uid".
        check(TargetKey.appUid(10123) && TargetKey.appUid(1010123), "apps (user 0 and 10)");
        for (int bad : new int[]{-1, 0, 1000, 2000, 1001000, 9999}) check(!TargetKey.appUid(bad), "not an app: " + bad);
        check(TargetKey.SDK == 33 && TargetKey.ATOMIC_SDK == 34, "13 with the focus check, 14 bound by Android");
        // sdk() reads Android's level by reflection: 0 without Android; the gate's JVM run has a stand-in android.os.Build.
        int level;
        try { level = Class.forName("android.os.Build$VERSION").getField("SDK_INT").getInt(null); } catch (ReflectiveOperationException e) { level = 0; }
        check(TargetKey.sdk() == level, "sdk() is Android's level, 0 without Android: " + TargetKey.sdk() + " vs " + level);

        // The program line: our class from our APK, nonce, uid, key and deadline; the folders only for a save.
        String[] cmd = TargetKey.command("/data/app/~~x==/base.apk", "a1b2", "/t/a1b2", 10123, 132, 99999, true, ".*\\.ppst", new String[]{"/a", "/b"});
        check(cmd[0].equals("/system/bin/app_process") && cmd[1].equals("-Djava.class.path=/data/app/~~x==/base.apk"), "app_process");
        check(cmd[3].equals("xyz.pocketui.app.TargetKey") && cmd[4].equals("a1b2") && cmd[5].equals("/t/a1b2") && cmd[6].equals("10123") && cmd[7].equals("132"), "class, nonce, token, uid, key");
        check(cmd[8].equals("99999") && cmd[9].equals("4000") && cmd.length == 13 && cmd[12].equals("/b"), "deadline; a save watches the folders");
        cmd = TargetKey.command("/x.apk", "n", "/t/n", 10123, 134, 5, false, ".*\\.ppst", new String[]{"/a"});
        check(cmd.length == 11 && cmd[9].equals("0") && cmd[10].equals("-"), "load watches nothing");
        cmd = TargetKey.command("/x.apk", "n", "/t/n", 10123, 132, 5, true, "-", new String[0]);
        check(cmd.length == 11 && cmd[9].equals("0"), "an emulator whose states we don't know: no watch");

        // Every emulator of the menu: its state files match its pattern (names as the apps write them), others don't.
        String[][] names = {
            {"org.ppsspp.ppsspp", "ULUS10041_1.00_0.ppst"}, {"org.ppsspp.ppssppgold", "NPUH10091_1.00_2.ppst"},
            {"org.dolphinemu.dolphinemu", "GALE01.s01"}, {"com.armsx2", "SLUS-20062 (ABCD1234).01.p2s"},
            {"xyz.nethersx2.android", "SLES-50330 (1A2B3C4D).00.p2s"}, {"org.azahar_emu.azahar", "00040000001B5000.01.cst"},
            {"io.github.lime3ds.android", "0004000000030800.00.cst"}, {"com.github.stenzek.duckstation", "SLUS-00594_1.sav"},
            {"com.dsemu.drastic", "game_0.dss"}, {"com.retroarch", "Game.state1"}, {"com.retroarch.aarch64", "Game.state"},
        };
        for (String[] n : names) {
            String p = EmulatorKeys.statePattern(n[0]);
            check(n[1].matches(p), n[0] + " " + n[1] + " ~ " + p);
            check(!"cover.png".matches(p) && !(n[1] + ".tmp").matches(p), n[0] + ": only its states");
            check(EmulatorKeys.stateDirs(n[0], "/storage/emulated/0").length > 0, n[0] + " has state folders");
            for (String d : EmulatorKeys.stateDirs(n[0], "/storage/emulated/0")) check(d.startsWith("/storage/emulated/0/"), d);
        }
        // hakuX, Cemu, WatermelonDS and N64 apps (app-private or user-chosen SAF state folder): no fixed state directory, so never falsely "Saved".
        java.util.List<String> unknown = java.util.Arrays.asList(
            "com.rfandango.haku_x", "info.cemu.cemu", "info.cemu.Cemu",
            "me.magnum.melondualds", "me.magnum.melondualds.nightly", "me.magnum.melondualds.playstore",
            "io.github.gopher64.gopher64", "com.joeysretro.joey64",
            "org.mupen64plusae.v3.fzurita.pro", "org.mupen64plusae.v3.fzurita", "org.mupen64plusae.v3.alpha");
        for (String app : unknown) {
            check(EmulatorKeys.statePattern(app).equals("-") && EmulatorKeys.stateDirs(app, "/s").length == 0, app + ": folders unknown, so never \"Saved\"");
        }
        for (String app : EmulatorKeys.APPS) check(EmulatorKeys.stateDirs(app, "/s").length > 0 || unknown.contains(app), "known: " + app);
    }

    /**
     * The launch note and the press slot: a launch id that could not be written leaves the presses
     * locked, so a stale press can't match the old id; a press taken over ends with exactly its own token, never a newer one's.
     */
    private static void launchNoteAndSlot() {
        try {
            java.io.File dir = java.nio.file.Files.createTempDirectory("extras-note").toFile();
            java.io.File shared = java.nio.file.Files.createTempDirectory("extras-shared").toFile();
            try {
                java.util.Set<String> failing = new java.util.HashSet<>();
                LaunchNote.Writer w = (f, text) -> {
                    if (failing.contains(f.getName()) || !f.getParentFile().canWrite()) return false;
                    try { java.nio.file.Files.write(f.toPath(), text.getBytes("UTF-8")); return true; } catch (java.io.IOException e) { return false; }
                };
                LaunchNote.Result ok = LaunchNote.Result.PUBLISHED, locked = LaunchNote.Result.LOCKED, failed = LaunchNote.Result.FAILED;
                check(LaunchNote.publish(dir, shared, "org.ppsspp.ppsspp", "old1", w) == ok && LaunchNote.launch(dir).equals("old1") && !LaunchNote.locked(dir, shared), "a launch published");
                // The note can't be written: the old id stays in the file, but the presses are locked until the next start.
                failing.add(LaunchNote.NOTE);
                check(LaunchNote.publish(dir, shared, "org.ppsspp.ppsspp", "new2", w) == locked, "a failed note write locks");
                String stale = "old1";
                check(LaunchNote.locked(dir, shared) || !stale.equals(LaunchNote.launch(dir)), "a stale press made with the old id is refused");
                failing.clear();
                check(LaunchNote.publish(dir, shared, "org.ppsspp.ppsspp", "new3", w) == ok && !LaunchNote.locked(dir, shared) && LaunchNote.launch(dir).equals("new3"), "the next start unlocks");
                // No lock can be written: the old note goes first, then the new one (or none).
                failing.add(LaunchNote.LOCK);
                check(LaunchNote.publish(dir, shared, "org.ppsspp.ppsspp", "new4", w) == ok && LaunchNote.launch(dir).equals("new4"), "without a lock: the new id replaces the old");
                failing.add(LaunchNote.NOTE);
                check(LaunchNote.publish(dir, shared, "org.ppsspp.ppsspp", "new5", w) == locked && LaunchNote.launch(dir).isEmpty(), "neither written: no id at all");
                failing.clear();
                check(LaunchNote.publish(dir, shared, "org.ppsspp.ppsspp", "old6", w) == ok, "back to normal");
                // A read-only note folder takes neither the lock nor the removal of the old note.
                check(dir.setWritable(false, false), "a read-only note folder");
                if (!dir.canWrite()) {
                    check(LaunchNote.publish(dir, shared, "org.ppsspp.ppsspp", "new7", w) == locked, "the lock goes to the shared folder");
                    check(LaunchNote.launch(dir).equals("old6") && LaunchNote.locked(dir, shared), "the old id is still there, but locked");
                    check(shared.setWritable(false, false), "the shared folder read-only too");
                    new java.io.File(shared, LaunchNote.LOCK).delete();
                    if (!shared.canWrite()) {
                        check(LaunchNote.publish(dir, shared, "org.ppsspp.ppsspp", "new8", w) == failed, "no lock anywhere: FAILED, the game must not start");
                        check(LaunchNote.publish(dir, null, "org.ppsspp.ppsspp", "new9", w) == failed, "no shared folder: FAILED");
                    }
                    shared.setWritable(true, false);
                }
                dir.setWritable(true, false);
                // Writable again: the next start publishes and removes both locks.
                new java.io.File(shared, LaunchNote.LOCK).createNewFile();
                check(LaunchNote.publish(dir, shared, "org.ppsspp.ppsspp", "new10", w) == ok && !LaunchNote.locked(dir, shared), "both locks gone after a good start");
            } finally {
                dir.setWritable(true, false);
                shared.setWritable(true, false);
                for (java.io.File d : new java.io.File[]{dir, shared}) { for (java.io.File f : d.listFiles()) f.delete(); d.delete(); }
            }

            java.io.File tokens = java.nio.file.Files.createTempDirectory("extras-press").toFile();
            try {
                PressSlot slot = new PressSlot();
                PressSlot.Job a = slot.take(0, 100);
                check(a != null && slot.busy() && slot.take(50, 200) == null, "one press at a time");
                java.io.File ta = new java.io.File(tokens, "a");
                check(ta.createNewFile() && a.attach(ta) && ta.exists(), "A's token");
                // A hangs; its time runs out; B takes over: A's token goes.
                PressSlot.Job b = slot.take(150, 300);
                check(b != null && !ta.exists() && a.dead(), "B took over: A's token is gone");
                // B hangs before making its token; C takes over from B.
                PressSlot.Job c = slot.take(350, 500);
                check(c != null, "C took over from B");
                java.io.File tc = new java.io.File(tokens, "c");
                check(tc.createNewFile() && c.attach(tc), "C's token");
                // B comes back late and makes its token: it is dropped at once, C's stays.
                java.io.File tb = new java.io.File(tokens, "b");
                check(tb.createNewFile() && !b.attach(tb) && !tb.exists(), "B, taken over, loses its late token");
                check(tc.exists(), "C keeps its token");
                // A and B finishing late don't free C's slot.
                slot.release(a);
                slot.release(b);
                check(slot.busy() && slot.take(400, 600) == null, "C still holds the slot");
                slot.release(c);
                check(!slot.busy(), "free after C");
            } finally {
                for (java.io.File f : tokens.listFiles()) f.delete();
                tokens.delete();
            }
        } catch (java.io.IOException e) {
            throw new AssertionError("launchNoteAndSlot: " + e, e);
        }
    }

    /** Android's global settings and the journal on disk, as `Extras.setSwitch`/`grant` use them (each call loads it anew). */
    private static final class Android implements ExtrasJournal.Global {
        final java.util.Map<String, String> global = new java.util.HashMap<>();
        java.util.Properties disk = new java.util.Properties();
        boolean diskFull, unreadable;
        /** Settings Android refuses to write (a SecurityException). */
        final java.util.Set<String> refuses = new java.util.HashSet<>();

        /** Someone else (the player in Android) changes a setting right after pocket-ui first read it. */
        final java.util.Map<String, String> changeAfterRead = new java.util.HashMap<>();

        public String get(String name) {
            String v = global.get(name);
            String next = changeAfterRead.remove(name);
            if (next != null) global.put(name, next);
            return v;
        }

        /** Android's putString: false for a setting in `rejects`, a SecurityException for one in `refuses`. */
        final java.util.Set<String> rejects = new java.util.HashSet<>();

        public boolean put(String name, String value) {
            if (refuses.contains(name)) throw new SecurityException("refused " + name);
            if (rejects.contains(name)) return false;
            global.put(name, value);
            return true;
        }

        private java.util.Properties load() {
            if (unreadable) return null;
            java.util.Properties p = new java.util.Properties();
            p.putAll(disk);
            return p;
        }

        private boolean save(java.util.Properties p) {
            if (diskFull) return false;
            disk = new java.util.Properties();
            disk.putAll(p);
            return true;
        }

        String set(String sw, boolean on) {
            return ExtrasJournal.set(ExtrasJournal.switchOf(sw), on, load(), this, this::save);
        }

        String takeBack() {
            // Not caught: Take back reports a refusal as its answer, it never throws past `Extras.grant`.
            return ExtrasJournal.takeBack(ExtrasJournal.SWITCHES, load(), this, this::save);
        }

        boolean on(String sw) { return ExtrasJournal.switchOn(ExtrasJournal.switchOf(sw), this); }

        String awake() { return global.get("stay_on_while_plugged_in"); }
    }

    /** The switches' Off and the grant's Take back undo only what pocket-ui changed, back to Android's value before it. */
    private static void switchJournal() {
        // A refused On leaves no entry Take back could never write: Android still has it, so it goes without a write.
        Android a = new Android();
        a.put("heads_up_notifications_enabled", "1");
        a.rejects.add("heads_up_notifications_enabled");
        check(!a.set("heads_up", true).isEmpty() && "1".equals(a.get("heads_up_notifications_enabled")), "a refused On is reported");
        check(a.takeBack().isEmpty() && a.disk.isEmpty(), "Take back after a refused On has nothing to write: " + a.disk);
        // The same for a refused Off of the player's own Stay awake.
        a = new Android();
        a.put("stay_on_while_plugged_in", "7");
        a.rejects.add("stay_on_while_plugged_in");
        check(!a.set("awake", false).isEmpty() && "7".equals(a.awake()), "a refused Off is reported, 7 stays");
        check(a.takeBack().isEmpty() && a.disk.isEmpty(), "Take back after a refused Off has nothing to write: " + a.disk);
        // A restore Android took but whose journal save failed: the retry writes nothing (the key may be blocked by now).
        a = new Android();
        a.put("heads_up_notifications_enabled", "1");
        check(a.set("heads_up", true).isEmpty(), "pop-ups off");
        a.diskFull = true;
        check(!a.takeBack().isEmpty() && "1".equals(a.get("heads_up_notifications_enabled")), "restored, journal not saved: reported");
        a.diskFull = false;
        a.rejects.add("heads_up_notifications_enabled");
        check(a.takeBack().isEmpty() && a.disk.isEmpty(), "the retry drops the entry Android already has: " + a.disk);

        // A partly refused Off of the player's own 0/0/0 keeps the refused scale pending: after the refusal is lifted, On and
        // Off end all Off (0/1/1 again).
        String[] scales = {"window_animation_scale", "transition_animation_scale", "animator_duration_scale"};
        a = new Android();
        for (String k : scales) a.put(k, "0");
        a.rejects.add(scales[0]);
        check(!a.set("animations", false).isEmpty() && "0".equals(a.get(scales[0])), "a partly refused Off is reported");
        a.rejects.clear();
        check(a.set("animations", true).isEmpty() && a.on("animations"), "On after the refusal");
        check(a.set("animations", false).isEmpty() && !a.on("animations"), "Off");
        for (String k : scales) check("1".equals(a.get(k)), "every scale Off: " + a.global);
        check(a.takeBack().isEmpty(), "Take back");
        for (String k : scales) check("0".equals(a.get(k)), "Take back returns the player's 0s: " + a.global);

        // On decides on one read: a scale the player changes in between is not written over without its old value journaled.
        String[] anim = {"window_animation_scale", "transition_animation_scale", "animator_duration_scale"};
        a = new Android();
        a.put(anim[0], "0");
        a.put(anim[1], "1");
        a.put(anim[2], "1");
        a.changeAfterRead.put(anim[0], "1");
        a.set("animations", true);
        check(!"0".equals(a.get(anim[0])) || a.disk.containsKey("global/" + anim[0]),
            "no write over the player's change without a journal: " + a.global + " " + a.disk);

        // Take back must not end the grant when a restore failed: the journal stays and the row says why.
        a = new Android();
        for (String k : anim) a.put(k, "1.0");
        check(a.set("animations", true).isEmpty(), "animations off");
        a.refuses.add("window_animation_scale");
        check(!a.takeBack().isEmpty(), "a refused restore is reported, so the grant is not taken back");
        check("1.0".equals(a.disk.getProperty("global/window_animation_scale")), "the refused one stays journaled: " + a.disk);
        a.refuses.clear();
        a.rejects.add("window_animation_scale");
        check(!a.takeBack().isEmpty(), "a restore Android answers with false is reported too");
        check("1.0".equals(a.disk.getProperty("global/window_animation_scale")), "and stays journaled: " + a.disk);
        a.rejects.clear();
        check(a.takeBack().isEmpty(), "Take back again once Android allows it");
        for (String k : anim) check("1.0".equals(a.get(k)), "then 1.0 is back: " + k + "=" + a.get(k));
        a = new Android();
        a.put("heads_up_notifications_enabled", "1");
        check(a.set("heads_up", true).isEmpty(), "pop-ups off");
        a.unreadable = true;
        check(!a.takeBack().isEmpty(), "an unreadable journal stops Take back");
        a.unreadable = false;
        a.diskFull = true;
        check(!a.takeBack().isEmpty(), "a journal that can't be updated stops Take back");
        check(a.disk.containsKey("global/heads_up_notifications_enabled"), "its entry stays");

        // Off must not report success when the journal could not be cleaned up (a later Take back would replay it).
        a = new Android();
        a.put("heads_up_notifications_enabled", "1");
        check(a.set("heads_up", true).isEmpty(), "pop-ups off again");
        a.diskFull = true;
        check(!a.set("heads_up", false).isEmpty(), "Off reports the journal it could not update");

        // Stay awake is a charger bitmask: any non-zero value is awake on some charger, only 0 reads Off.
        for (String v : new String[]{"1", "2", "3", "4", "7"}) {
            a = new Android();
            a.put("stay_on_while_plugged_in", v);
            check(a.on("awake"), "stay_on " + v + " reads On");
            check(a.set("awake", false).isEmpty() && "0".equals(a.awake()) && !a.on("awake"), "Off ends 0 from " + v);
            check(a.takeBack().isEmpty() && v.equals(a.awake()), "Take back returns " + v + ": " + a.awake());
        }

        // Mixed scales (0, 1, 1): the row reads Off; On journals only what it changes, Off leaves the player's 0.
        a = new Android();
        a.put(anim[0], "0");
        a.put(anim[1], "1");
        a.put(anim[2], "1");
        check(!a.on("animations"), "mixed scales read Off");
        check(a.set("animations", true).isEmpty() && a.on("animations"), "On");
        check(!a.disk.containsKey("global/" + anim[0]), "the scale already 0 is not journaled: " + a.disk);
        check(a.set("animations", false).isEmpty() && !a.on("animations"), "Off");
        check("0".equals(a.get(anim[0])) && "1".equals(a.get(anim[1])) && "1".equals(a.get(anim[2])),
            "Off gives back 0, 1, 1: " + a.global);
        check(a.takeBack().isEmpty() && "0".equals(a.get(anim[0])), "Take back leaves the player's 0");

        // Take back leaves a switch the user set in Android alone (Mini V2, 0.8.0-android.1: "Stay awake" was on before us).
        a = new Android();
        a.put("stay_on_while_plugged_in", "7");
        a.put("heads_up_notifications_enabled", "1");
        check(a.on("awake"), "the row reads Android: Stay awake On");
        check(a.set("heads_up", true).isEmpty() && a.on("heads_up"), "pocket-ui turns pop-ups off");
        check(a.takeBack().isEmpty(), "Take back succeeds");
        check("7".equals(a.awake()), "Take back leaves a switch the user set in Android alone: " + a.awake());
        check("1".equals(a.get("heads_up_notifications_enabled")), "Take back undoes pocket-ui's own switch");
        check(a.disk.isEmpty(), "nothing left to undo after Take back: " + a.disk);

        // The device's sequence: Android's 7, Off (the player's wish), On, Take back: Android's 7 again.
        a = new Android();
        a.put("stay_on_while_plugged_in", "7");
        check(a.set("awake", false).isEmpty() && !a.on("awake"), "Off on the user's own switch really ends Off: " + a.awake());
        check(a.set("awake", true).isEmpty() && a.on("awake"), "On again");
        check(a.takeBack().isEmpty(), "Take back succeeds");
        check("7".equals(a.awake()), "Off, On, Take back puts back the user's 7: " + a.awake());
        check(a.on("awake"), "the row reads On after Take back, as Android has it");

        // Cycles on the user's own switch: every Off ends Off, every On ends On, Take back still knows the 7.
        a = new Android();
        a.put("stay_on_while_plugged_in", "7");
        for (int i = 0; i < 3; i++) {
            check(a.set("awake", false).isEmpty() && !a.on("awake"), "Off ends Off, round " + i + ": " + a.awake());
            check(a.set("awake", true).isEmpty() && a.on("awake"), "On ends On, round " + i);
        }
        check(a.set("awake", false).isEmpty() && !a.on("awake"), "the last Off ends Off");
        check(a.takeBack().isEmpty(), "Take back succeeds");
        check("7".equals(a.awake()), "after the cycles Take back puts back 7: " + a.awake());

        // The normal case: pocket-ui turned it on, Off puts back exactly the old value (also one that isn't Android's default).
        for (String old : new String[]{"0", null}) {
            a = new Android();
            if (old != null) a.put("stay_on_while_plugged_in", old);
            for (int i = 0; i < 2; i++) {
                check(a.set("awake", true).isEmpty() && a.on("awake"), "On from " + old);
                check(a.set("awake", false).isEmpty() && !a.on("awake"), "Off from " + old);
                String want = old == null ? "0" : old;
                check(want.equals(a.awake()), "Off puts back " + want + ", round " + i + ": " + a.awake());
                check(a.disk.isEmpty(), "nothing journaled after Off of our own On: " + a.disk);
            }
            check(a.takeBack().isEmpty(), "Take back succeeds");
            check((old == null ? "0" : old).equals(a.awake()), "Take back after Off changes nothing: " + a.awake());
        }

        // Animations: Android's exact old text back ("1.0"); the user's own 0.0 stays through Take back, Off still ends Off.
        a = new Android();
        for (String k : anim) a.put(k, "1.0");
        check(a.set("animations", true).isEmpty() && a.on("animations"), "animations off");
        check(a.set("animations", false).isEmpty() && !a.on("animations"), "animations back");
        for (String k : anim) check("1.0".equals(a.get(k)), "exactly 1.0 back: " + k + "=" + a.get(k));
        a = new Android();
        for (String k : anim) a.put(k, "0.0");
        check(a.on("animations"), "the user's 0.0 reads On");
        check(a.takeBack().isEmpty(), "Take back succeeds");
        for (String k : anim) check("0.0".equals(a.get(k)), "Take back leaves the user's 0.0: " + k + "=" + a.get(k));
        check(a.set("animations", false).isEmpty() && !a.on("animations"), "Off on the user's 0.0 ends Off");
        check(a.takeBack().isEmpty(), "Take back succeeds");
        for (String k : anim) check("0.0".equals(a.get(k)), "Take back after Off returns the user's 0.0: " + k + "=" + a.get(k));

        // A stale Off on a switch that already reads Off changes nothing and journals nothing.
        a = new Android();
        a.put("heads_up_notifications_enabled", "1");
        check(a.set("heads_up", false).isEmpty() && "1".equals(a.get("heads_up_notifications_enabled")) && a.disk.isEmpty(),
            "Off on Off leaves pop-ups as they are");

        // The journal can't be kept: Off on the user's own switch writes nothing (else Take back could never return it).
        a = new Android();
        a.put("stay_on_while_plugged_in", "7");
        a.diskFull = true;
        check(!a.set("awake", false).isEmpty() && "7".equals(a.awake()), "no journal, no Off: " + a.awake());
    }

    private static boolean contains(int[] rows, int row) {
        for (int r : rows) if (r == row) return true;
        return false;
    }
}
