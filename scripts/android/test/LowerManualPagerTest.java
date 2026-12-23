package xyz.pocketui.app;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

/**
 * The lower screen companion's rules (LowerManualPager). Runs on the JVM: scripts/android/test/lower-manual-pager.sh
 */
public final class LowerManualPagerTest {
    static int checks;

    static void require(boolean value, String message) {
        checks++;
        if (!value) throw new AssertionError(message);
    }

    static boolean near(float a, float b) { return Math.abs(a - b) < 0.01f; }

    static boolean[] has(boolean manual, boolean map, boolean box, boolean guide, boolean trophies) {
        return new boolean[]{manual, map, box, guide, trophies};
    }

    public static void main(String[] args) throws IOException {
        tabs();
        pages();
        sizes();
        panAndZoom();
        gestures();
        guide();
        files();
        pageFolder();
        words();
        labelsFit();
        cache();
        pinchZoomAndViewportRoundtrip();
        multiMapAndSharedPaths();
        markdownWalkthroughAndChapters();
        schemaV2BookmarkJsonRoundtrip();
        intentBudgetClampsHugeMapLists();
        intentBudgetDropsOversizedBookmarkJson();
        System.out.println("LowerManualPagerTest ok (" + checks + " checks)");
    }

    static void tabs() {
        final int M = LowerManualPager.MANUAL, P = LowerManualPager.MAP, B = LowerManualPager.BOX;
        final int G = LowerManualPager.GUIDE, T = LowerManualPager.TROPHIES;
        final int NONE = LowerManualPager.NONE, DESK = LowerManualPager.DESK;
        require(LowerManualPager.TAB_NAMES.length == LowerManualPager.TABS, "a name for every tab");
        require(Arrays.asList(LowerManualPager.TAB_NAMES).equals(Arrays.asList("Manual", "Map", "Box", "Guide", "Trophies")), "tab order");
        boolean[] all = has(true, true, true, true, true);
        // Fallback order: Manual, Map, Box, Guide, Trophies, none.
        require(LowerManualPager.settle(M, all) == M, "manual first");
        require(LowerManualPager.settle(M, has(false, true, true, true, true)) == P, "no manual: map");
        require(LowerManualPager.settle(M, has(false, false, true, true, true)) == B, "no manual or map: box");
        require(LowerManualPager.settle(M, has(false, false, false, true, true)) == G, "then the guide");
        require(LowerManualPager.settle(M, has(false, false, false, false, true)) == T, "then trophies");
        require(LowerManualPager.settle(M, has(false, false, false, false, false)) == NONE, "nothing: none");
        // A tab that still has content stays (pause and back keeps the tab).
        require(LowerManualPager.settle(G, all) == G, "guide stays");
        require(LowerManualPager.settle(T, has(true, false, false, false, true)) == T, "trophies stay");
        // A tab that lost its content (a broken PDF found late) moves on in order.
        require(LowerManualPager.settle(B, has(true, false, false, true, false)) == M, "lost box: first left");
        require(LowerManualPager.settle(NONE, all) == M, "none asks for the first");
        require(LowerManualPager.settle(DESK, has(false, false, false, true, false)) == G, "desk is no content tab");
        require(LowerManualPager.settle(99, all) == M && LowerManualPager.settle(-7, all) == M, "out of range");

        // Next: Manual, Map, Box, Guide, Trophies, then the desk; tabs without content are skipped.
        int at = M;
        List<Integer> round = new ArrayList<>();
        while (at != DESK && round.size() <= LowerManualPager.TABS) { round.add(at); at = LowerManualPager.cycle(at, all); }
        require(round.equals(Arrays.asList(M, P, B, G, T)), "full round " + round);
        boolean[] some = has(true, false, false, true, false);
        require(LowerManualPager.cycle(M, some) == G && LowerManualPager.cycle(G, some) == DESK, "round skips empty tabs");
        require(LowerManualPager.cycle(NONE, some) == M, "from nothing: the first");
        require(LowerManualPager.cycle(DESK, all) == DESK, "the desk ends the round");
        require(LowerManualPager.cycle(M, has(false, false, false, false, false)) == DESK, "nothing: desk");
        require(LowerManualPager.count(some) == 2 && LowerManualPager.count(has(false, false, false, false, false)) == 0, "count");

        // The desk's tiles: every tab with content in order, then Screen off.
        require(Arrays.equals(LowerManualPager.deskTiles(all), new int[]{M, P, B, G, T, LowerManualPager.SCREEN_OFF}), "all tiles");
        require(Arrays.equals(LowerManualPager.deskTiles(some), new int[]{M, G, LowerManualPager.SCREEN_OFF}), "some tiles");
        require(Arrays.equals(LowerManualPager.deskTiles(has(false, false, false, false, false)), new int[]{LowerManualPager.SCREEN_OFF}), "Screen off always");
        require(LowerManualPager.SCREEN_OFF > LowerManualPager.DESK && LowerManualPager.DESK >= LowerManualPager.TABS, "markers apart from tabs");

        require(near(LowerManualPager.zoomFor(P), 3.5f) && near(LowerManualPager.zoomFor(M), 2.2f) && near(LowerManualPager.zoomFor(B), 2.2f), "zoom per tab");
    }

    static void pages() {
        require(LowerManualPager.clampPage(-3, 24) == 0 && LowerManualPager.clampPage(30, 24) == 23 && LowerManualPager.clampPage(5, 24) == 5, "clamp");
        require(LowerManualPager.clampPage(4, 0) == 0 && LowerManualPager.clampPage(4, -1) == 0, "no pages");
        require(LowerManualPager.pageLabel(2, 24).equals("Page 3 / 24"), "label");
        require(LowerManualPager.pageLabel(99, 24).equals("Page 24 / 24") && LowerManualPager.pageLabel(0, 0).isEmpty(), "label clamps");
        require(Arrays.equals(LowerManualPager.keepPages(5, 24), new int[]{5, 6, 4}), "neighbours");
        require(Arrays.equals(LowerManualPager.keepPages(0, 24), new int[]{0, 1}), "first page");
        require(Arrays.equals(LowerManualPager.keepPages(23, 24), new int[]{23, 22}), "last page");
        require(Arrays.equals(LowerManualPager.keepPages(0, 1), new int[]{0}), "one page");
        require(LowerManualPager.keepPages(0, 0).length == 0, "no pages, no keep");
        require(LowerManualPager.keepPages(7, 24).length <= LowerManualPager.CACHE_PAGES, "keep within the cache");
    }

    static void sizes() {
        // A4 portrait (595 x 842 pt) on a 1920 x 1000 page area: fitted to the height.
        require(near(LowerManualPager.fitScale(595, 842, 1920, 1000), 1000f / 842f), "fit by height");
        require(near(LowerManualPager.fitScale(2000, 500, 1000, 1000), 0.5f), "fit by width");
        require(LowerManualPager.fitScale(0, 842, 1920, 1000) == 0f && LowerManualPager.fitScale(595, 842, 0, 1000) == 0f, "nothing to fit");
        require(LowerManualPager.fitScale(Float.NaN, 842, 1920, 1000) == 0f, "NaN size");
        // The playing desk (the panel's width, 72 % of its height) fills its padded place on the Duo, 720x720 and
        // 1920x1080, cutting at most a few percent at its edges; an older 4:3 calm picture is fitted whole, never cut.
        for (int[] panel : new int[][]{{1280, 960, 2}, {720, 720, 2}, {1920, 1080, 3}, {1024, 768, 1}}) {
            float dw = panel[0], dh = Math.round(panel[1] * LowerManualPager.DESK_PICTURE), pad = 14 * panel[2];
            float vw = dw - 2 * pad, vh = dh - 2 * pad;
            float k = LowerManualPager.deskScale(dw, dh, vw, vh);
            require(dw * k >= vw - 0.5f && dh * k >= vh - 0.5f, "desk fills " + panel[0] + "x" + panel[1]);
            require(dw * k <= vw * LowerManualPager.DESK_CROP + 0.5f && dh * k <= vh * LowerManualPager.DESK_CROP + 0.5f, "desk cut a little " + panel[0] + "x" + panel[1]);
            float old = LowerManualPager.deskScale(panel[0], panel[1], vw, vh);
            require(panel[0] * old <= vw + 0.5f && panel[1] * old <= vh + 0.5f, "a calm picture whole " + panel[0] + "x" + panel[1]);
        }
        require(LowerManualPager.deskScale(0, 10, 100, 100) == 0f, "no desk");
        int[] fit = LowerManualPager.renderSize(595, 842, 1920, 1000, 1f);
        require(fit[1] == 1000 && Math.abs(fit[0] - 707) <= 1, "1x fills the area " + Arrays.toString(fit));
        int[] glass = LowerManualPager.renderSize(595, 842, 1920, 1000, LowerManualPager.ZOOM);
        require(glass[1] == 2200 && Math.abs(glass[0] - 1554) <= 1, "zoomed render sharp " + Arrays.toString(glass));
        // Caps: 1920 at 1x, 3840 zoomed, aspect kept.
        int[] big = LowerManualPager.renderSize(842, 595, 4000, 3000, 1f);
        require(big[0] == LowerManualPager.FIT_EDGE && Math.abs(big[1] - 1357) <= 1, "1x cap " + Arrays.toString(big));
        int[] bigZoom = LowerManualPager.renderSize(842, 595, 4000, 3000, 3.5f);
        require(bigZoom[0] == LowerManualPager.ZOOM_EDGE && Math.abs(bigZoom[1] - 2714) <= 1, "zoom cap " + Arrays.toString(bigZoom));
        require(Arrays.equals(LowerManualPager.renderSize(595, 842, 0, 0, 1f), new int[]{1, 1}), "no area yet");
        require(Arrays.equals(LowerManualPager.renderSize(0, 0, 1920, 1000, 1f), new int[]{1, 1}), "empty page");
        int[] sliver = LowerManualPager.renderSize(10000, 1, 1920, 1000, 1f);
        require(sliver[0] >= 1 && sliver[1] >= 1, "never a 0 pixel bitmap");

        // Decode steps: edge cap and pixel cap, powers of two.
        require(LowerManualPager.sampleSize(1000, 700, LowerManualPager.BOX_EDGE, LowerManualPager.BOX_PIXELS) == 1, "small box as is");
        require(LowerManualPager.sampleSize(6000, 4000, LowerManualPager.BOX_EDGE, LowerManualPager.BOX_PIXELS) == 2, "big box halved");
        require(LowerManualPager.sampleSize(4096, 4096, LowerManualPager.MAP_EDGE, LowerManualPager.MAP_PIXELS) == 2, "16 MP map halved by the pixel cap");
        require(LowerManualPager.sampleSize(3400, 3400, LowerManualPager.MAP_EDGE, LowerManualPager.MAP_PIXELS) == 1, "11.6 MP map whole");
        require(LowerManualPager.sampleSize(16384, 1024, LowerManualPager.MAP_EDGE, LowerManualPager.MAP_PIXELS) == 2, "long map by its edge");
        for (int[] s : new int[][]{{20000, 15000}, {8193, 2}, {65535, 65535}, {5000, 5000}}) {
            int sample = LowerManualPager.sampleSize(s[0], s[1], LowerManualPager.MAP_EDGE, LowerManualPager.MAP_PIXELS);
            require(Integer.bitCount(sample) == 1, "power of two");
            require(Math.max(s[0], s[1]) / sample <= LowerManualPager.MAP_EDGE, "edge under the cap");
            require((long) (s[0] / sample) * (s[1] / sample) <= LowerManualPager.MAP_PIXELS, "pixels under the cap");
        }
        require(LowerManualPager.sampleSize(0, 0, 100, 100) == 1 && LowerManualPager.sampleSize(-1, 5, 100, 100) == 1, "unknown size");
        require((long) LowerManualPager.MAP_PIXELS * 4 < 100L * 1024 * 1024, "map under the draw limit");

        // Page area changes: the page turning row coming and going keeps the cache.
        require(!LowerManualPager.rerender(1900, 1000, 1900, 948), "row change keeps pages");
        require(LowerManualPager.rerender(1900, 1000, 1900, 700), "big change renders again");
        require(LowerManualPager.rerender(1900, 1000, 2400, 1000), "wider renders again");
        require(LowerManualPager.rerender(0, 0, 1900, 1000), "first size renders");
    }

    static void panAndZoom() {
        // Content smaller than the view: centred, whatever the offset.
        require(near(LowerManualPager.clampPan(-500, 700, 1900), 600f), "centred");
        require(near(LowerManualPager.clampPan(500, 1900, 1900), 0f), "exact fit");
        // Larger: no gap at either edge.
        require(near(LowerManualPager.clampPan(50, 3000, 1000), 0f), "no gap at the start");
        require(near(LowerManualPager.clampPan(-2500, 3000, 1000), -2000f), "no gap at the end");
        require(near(LowerManualPager.clampPan(-800, 3000, 1000), -800f), "free in between");

        // A 1200 wide page centred in a 1900 wide area (offset 350), double tap at its middle (x 950): stays centred.
        float z = LowerManualPager.ZOOM;
        float o = LowerManualPager.zoomOffset(950, 350, 1f, z, 1200, 1900);
        require(near(o, 950 - 600 * z), "middle stays in the middle " + o);
        // Tap near the page's left edge: the zoomed page starts at the view's edge (no gap), not further.
        float left = LowerManualPager.zoomOffset(360, 350, 1f, z, 1200, 1900);
        require(near(left, 0f), "left edge flush " + left);
        float right = LowerManualPager.zoomOffset(1540, 350, 1f, z, 1200, 1900);
        require(near(right, 1900 - 1200 * z), "right edge flush " + right);
        // A narrow page that still fits zoomed stays centred on that axis.
        require(near(LowerManualPager.zoomOffset(610, 600, 1f, z, 700, 1900), (1900 - 700 * z) / 2f), "still fits: centred");
        // Height: a 1000 tall page in a 1000 tall area, tap at the top quarter: that point moves to the middle.
        float top = LowerManualPager.zoomOffset(250, 0, 1f, z, 1000, 1000);
        require(near(top, 500 - 250 * z), "tapped point to the middle " + top);
        // And out again: back to the fitted, centred page.
        require(near(LowerManualPager.zoomOffset(400, top, z, 1f, 1000, 1000), 0f), "zoom out recentres");
        require(near(LowerManualPager.zoomOffset(10, -900, z, 1f, 700, 1900), 600f), "zoom out recentres width");
        // A map at 3.5x: every offset stays within the edges.
        float m = LowerManualPager.MAP_ZOOM;
        for (float tap = 0; tap <= 1000; tap += 125) {
            float off = LowerManualPager.zoomOffset(tap, 0, 1f, m, 1000, 1000);
            require(off <= 0f && off >= 1000 - 1000 * m - 0.01f, "map pan within edges at " + tap);
        }
    }

    static void gestures() {
        float slop = 16, width = 1900;
        final int NONE = LowerManualPager.G_NONE, NEXT = LowerManualPager.G_NEXT, PREV = LowerManualPager.G_PREV, TAP = LowerManualPager.G_TAP;
        // Swipes on the fitted page turn it: to the left goes forward.
        require(LowerManualPager.gesture(-400, 20, 200, slop, 600, width, false) == NEXT, "swipe left: next");
        require(LowerManualPager.gesture(400, -30, 250, slop, 1400, width, false) == PREV, "swipe right: previous");
        require(LowerManualPager.gesture(-60, 0, 200, slop, 900, width, false) == NONE, "too short to turn");
        require(LowerManualPager.gesture(-300, 280, 200, slop, 900, width, false) == NONE, "diagonal: no turn");
        require(LowerManualPager.gesture(0, -400, 200, slop, 900, width, false) == NONE, "vertical: no turn");
        require(LowerManualPager.gesture(-400, 0, 2000, slop, 900, width, false) == NONE, "slow drag: no turn");
        // Taps: edges turn, the middle is a tap (double tap zooms).
        require(LowerManualPager.gesture(2, 3, 90, slop, 100, width, false) == PREV, "left edge tap");
        require(LowerManualPager.gesture(-3, 2, 90, slop, 1850, width, false) == NEXT, "right edge tap");
        require(LowerManualPager.gesture(0, 0, 90, slop, 950, width, false) == TAP, "middle tap");
        require(LowerManualPager.gesture(0, 0, 1500, slop, 950, width, false) == NONE, "long press is no tap");
        // Zoomed: the finger pans, every tap is a tap (so a double tap zooms out at the edges too).
        require(LowerManualPager.gesture(-400, 20, 200, slop, 600, width, true) == NONE, "zoomed swipe pans");
        require(LowerManualPager.gesture(1, 1, 90, slop, 100, width, true) == TAP, "zoomed edge tap");
        // Pictures pass width 0: no edges, no paging.
        require(LowerManualPager.gesture(1, 1, 90, slop, 5, 0, false) == TAP, "picture edge tap is a tap");

        require(LowerManualPager.doubleTap(1000, 500, 500, 1200, 505, 498, slop), "double tap");
        require(!LowerManualPager.doubleTap(1000, 500, 500, 1000 + LowerManualPager.DOUBLE_TAP_MS + 1, 500, 500, slop), "too slow");
        require(!LowerManualPager.doubleTap(1000, 500, 500, 1150, 600, 500, slop), "too far apart");
        require(!LowerManualPager.doubleTap(0, 500, 500, 150, 500, 500, slop), "no first tap");
        require(!LowerManualPager.doubleTap(1000, 500, 500, 900, 500, 500, slop), "clock backwards");
    }

    static void guide() {
        List<String[]> all = LowerManualPager.guideSections("A -> B", "Remember the key", "A classic");
        require(all.size() == 3 && all.get(0)[0].equals("Controls") && all.get(1)[0].equals("Note") && all.get(2)[0].equals("About"), "section order");
        List<String[]> some = LowerManualPager.guideSections("   ", "My note\r\n", null);
        require(some.size() == 1 && some.get(0)[0].equals("Note") && some.get(0)[1].equals("My note"), "empty sections left out");
        require(LowerManualPager.guideSections(null, "", "\n\t ").isEmpty(), "nothing: no guide");
        require(LowerManualPager.tidy("\n\nOne\r\n\r\n\r\n\r\nTwo\n\n").equals("One\n\nTwo"), "tidy blank runs");
        require(LowerManualPager.tidy(null).isEmpty(), "tidy null");
        require(LowerManualPager.controlLines("A -> B \u00b7 B -> Y \u00b7 L1/R1 -> L/R \u00b7 HOME -> Pause")
            .equals("A -> B\nB -> Y\nL1/R1 -> L/R\nHOME -> Pause"), "controls one a line");
        require(LowerManualPager.controlLines("A -> B\nB -> Y \u00b7 X").equals("A -> B\nB -> Y \u00b7 X"), "own lines kept");
        require(LowerManualPager.controlLines("\u00b7 A -> B \u00b7\u00b7").equals("A -> B"), "empty parts dropped");
        require(LowerManualPager.hasText(" x ") && !LowerManualPager.hasText(" \n") && !LowerManualPager.hasText(null), "hasText");
    }

    static void files() throws IOException {
        File dir = Files.createTempDirectory("lower-manual").toFile();
        try {
            File empty = new File(dir, "empty.pdf");
            write(empty, new byte[0]);
            File junk = new File(dir, "junk.pdf");
            write(junk, "PK\u0003\u0004 this is a zip, not a manual".getBytes("ISO-8859-1"));
            File pdf = new File(dir, "manual.pdf");
            write(pdf, "%PDF-1.4\n1 0 obj\n".getBytes("ISO-8859-1"));
            File late = new File(dir, "late.pdf");
            byte[] padding = new byte[600];
            Arrays.fill(padding, (byte) ' ');
            write(late, concat(padding, "%PDF-1.7".getBytes("ISO-8859-1")));
            File tooLate = new File(dir, "toolate.pdf");
            byte[] longPadding = new byte[2048];
            Arrays.fill(longPadding, (byte) ' ');
            write(tooLate, concat(longPadding, "%PDF-1.7".getBytes("ISO-8859-1")));
            File cut = new File(dir, "cut.pdf");
            write(cut, "%PD".getBytes("ISO-8859-1"));
            File noDash = new File(dir, "nodash.pdf");
            write(noDash, "%PDFium notes".getBytes("ISO-8859-1"));
            File unreadable = new File(dir, "locked.pdf");
            write(unreadable, "%PDF-1.4".getBytes("ISO-8859-1"));
            boolean locked = unreadable.setReadable(false, false) && !unreadable.canRead();

            require(!LowerManualPager.usableFile(null) && !LowerManualPager.usableFile("") && !LowerManualPager.usableFile("  "), "no path");
            require(!LowerManualPager.usableFile(new File(dir, "missing.png").getPath()), "missing file");
            require(!LowerManualPager.usableFile(dir.getPath()), "a folder");
            require(!LowerManualPager.usableFile(empty.getPath()), "empty file");
            require(LowerManualPager.usableFile(junk.getPath()), "any readable file is usable");
            if (locked) require(!LowerManualPager.usableFile(unreadable.getPath()) && !LowerManualPager.looksLikePdf(unreadable.getPath()), "unreadable");

            require(LowerManualPager.looksLikePdf(pdf.getPath()), "a PDF");
            require(LowerManualPager.looksLikePdf(late.getPath()), "header after a few bytes");
            require(!LowerManualPager.looksLikePdf(tooLate.getPath()), "header past the first KiB");
            require(!LowerManualPager.looksLikePdf(junk.getPath()), "not a PDF");
            require(!LowerManualPager.looksLikePdf(cut.getPath()), "cut header");
            require(!LowerManualPager.looksLikePdf(noDash.getPath()), "header needs its dash");
            require(!LowerManualPager.looksLikePdf(empty.getPath()) && !LowerManualPager.looksLikePdf(null), "empty");
            require(!LowerManualPager.looksLikePdf(new File(dir, "missing.pdf").getPath()), "missing");
            require(!LowerManualPager.looksLikePdf("\u0000bad"), "bad path never throws");
            unreadable.setReadable(true, false);
        } finally {
            File[] files = dir.listFiles();
            if (files != null) for (File f : files) f.delete();
            dir.delete();
        }
    }

    /** A manual kept as page pictures: the folder's pictures in page order, nothing else. */
    static void pageFolder() throws IOException {
        File dir = Files.createTempDirectory("lower-pages").toFile();
        File inner = new File(dir, "003.jpg");
        try {
            write(new File(dir, "002.jpg"), new byte[]{1});
            write(new File(dir, "001.JPG"), new byte[]{1});
            write(new File(dir, "010.png"), new byte[]{1});
            write(new File(dir, "004.webp"), new byte[]{1});
            write(new File(dir, "005.jpeg"), new byte[]{1});
            write(new File(dir, "notes.txt"), new byte[]{1});
            write(new File(dir, "pages.json"), new byte[]{1});
            write(new File(dir, "006.jpg"), new byte[0]);
            require(inner.mkdir(), "a folder named like a page");
            String[] pages = LowerManualPager.pagePictures(dir.getPath());
            String[] names = new String[pages.length];
            for (int i = 0; i < pages.length; i++) names[i] = new File(pages[i]).getName();
            require(Arrays.equals(names, new String[]{"001.JPG", "002.jpg", "004.webp", "005.jpeg", "010.png"}), "pages in order " + Arrays.toString(names));
            require(LowerManualPager.isFolder(dir.getPath()) && !LowerManualPager.isFolder(pages[0]), "folder or not");
            require(LowerManualPager.pagePictures(pages[0]).length == 0, "a file is no folder of pages");
            require(LowerManualPager.pagePictures(inner.getPath()).length == 0, "an empty folder has no pages");
            require(LowerManualPager.pagePictures(new File(dir, "missing").getPath()).length == 0, "missing folder");
            require(LowerManualPager.pagePictures(null).length == 0 && LowerManualPager.pagePictures(" ").length == 0, "no path");
            require(!LowerManualPager.isFolder(null) && !LowerManualPager.isFolder("\u0000bad"), "bad path never throws");
        } finally {
            inner.delete();
            File[] files = dir.listFiles();
            if (files != null) for (File f : files) f.delete();
            dir.delete();
        }
        // A 2000 x 2800 scan shown 771 x 1080: half size still covers it, a quarter would not.
        require(LowerManualPager.pageSample(2000, 2800, new int[]{771, 1080}) == 2, "page sample");
        require(LowerManualPager.pageSample(2000, 2800, new int[]{1000, 1400}) == 2, "exact half");
        require(LowerManualPager.pageSample(2000, 2800, new int[]{1001, 1401}) == 1, "just over half: whole");
        require(LowerManualPager.pageSample(800, 1000, new int[]{1536, 1920}) == 1, "small scan: whole");
        require(LowerManualPager.pageSample(12000, 16000, new int[]{2880, 3840}) == 8, "huge scan: the pixel cap wins");
        require(LowerManualPager.pageSample(0, 0, new int[]{0, 0}) == 1, "no size");
    }

    /** The translated words: in place where given, English where missing or blank. */
    static void words() {
        String[] de = {"Notice", "Carte", "", "Guide", "Succ\u00e8s", "\u00c9cran \u00e9teint", "Retour"};
        require(LowerManualPager.word(de, LowerManualPager.W_MANUAL, "Manual").equals("Notice"), "given word");
        require(LowerManualPager.word(de, LowerManualPager.W_BOX, "Box").equals("Box"), "blank word: English");
        require(LowerManualPager.word(de, LowerManualPager.W_ABOUT, "About").equals("About"), "missing word: English");
        require(LowerManualPager.word(null, LowerManualPager.W_MAP, "Map").equals("Map"), "no words: English");
        require(LowerManualPager.TAB_WORDS.length == LowerManualPager.TABS, "a word for every tab");
    }

    // ---- labels that always fit

    /** Advance widths in em, each at or above the one of Roboto Bold (the Android typeface the tiles and the bar are
     *  measured in), so a label that fits here fits on a device. Not the host's fonts: they differ from machine to
     *  machine, and a headless JDK may have none at all. Accented letters take their base letter's width, marks none;
     *  CJK, kana and Hangul a full em; arrows and other symbols more than any Roboto glyph. */
    static final LowerManualPager.Measure WIDE = (text, size) -> {
        float em = 0f;
        for (int i = 0; i < text.length(); ) {
            int c = text.codePointAt(i);
            i += Character.charCount(c);
            em += emOf(c);
        }
        return em * size;
    };

    static float emOf(int c) {
        if (c == ' ') return 0.28f;
        if (c >= 0x1100 && c <= 0x11ff || c >= 0x2e80) return 1.0f;
        if (Character.getType(c) == Character.NON_SPACING_MARK) return 0f;
        String base = java.text.Normalizer.normalize(new String(Character.toChars(c)), java.text.Normalizer.Form.NFD);
        if (base.codePointAt(0) != c) return emOf(base.codePointAt(0));
        if ("ilj!'.,:;|".indexOf(c) >= 0) return 0.30f;
        if ("ftr()[]".indexOf(c) >= 0) return 0.40f;
        if (c == 'm' || c == 'w') return 0.92f;
        if (c == 'M' || c == 'W') return 0.95f;
        if (Character.isLowerCase(c) || Character.isDigit(c)) return 0.62f;
        if (Character.isUpperCase(c)) return 0.76f;
        return 1.1f;
    }

    /** `lower_reading::LABELS`, the English the translations are looked up by. */
    static final String[] LABELS = {"Manual", "Map", "Box", "Guide", "Achievements", "Screen off", "Back", "Notes", "Controls", "About the game"};

    /** The words every shipped language hands the view: `assets/i18n/<lang>.tsv` and its `brick-<lang>.tsv` (one table,
     *  the later line winning), English, and no words at all (the view's own English). */
    static List<String[]> languages(List<String> names) throws IOException {
        List<String[]> out = new ArrayList<>();
        names.add("none");
        out.add(new String[0]);
        names.add("en");
        out.add(LABELS.clone());
        File[] files = new File("assets/i18n").listFiles((dir, name) -> name.matches("[a-z][a-z]\\.tsv"));
        require(files != null && files.length >= 9, "the shipped translations are found (run from the repository)");
        Arrays.sort(files);
        for (File file : files) {
            String lang = file.getName().substring(0, 2);
            String[] words = new String[LABELS.length];
            for (File table : new File[]{file, new File(file.getParentFile(), "brick-" + lang + ".tsv")}) {
                if (!table.isFile()) continue;
                for (String line : Files.readAllLines(table.toPath(), java.nio.charset.StandardCharsets.UTF_8)) {
                    String[] cells = line.split("\t");
                    if (cells.length < 2) continue;
                    for (int i = 0; i < LABELS.length; i++) if (cells[0].equals(LABELS[i])) words[i] = cells[1];
                }
            }
            int found = 0;
            for (int i = 0; i < LowerManualPager.W_BACK + 1; i++) if (words[i] != null) found++;
            require(found >= 5, lang + ": the tile words are translated");
            names.add(lang);
            out.add(words);
        }
        return out;
    }

    /** The labels the view shows for `words` (`LowerManualView.setLabels`): the five tabs, then Screen off. */
    static String[] tileWords(String[] words) {
        String[] out = new String[LowerManualPager.TABS + 1];
        for (int t = 0; t < LowerManualPager.TABS; t++) out[t] = LowerManualPager.word(words, LowerManualPager.TAB_WORDS[t], LowerManualPager.TAB_NAMES[t]);
        out[LowerManualPager.TABS] = LowerManualPager.word(words, LowerManualPager.W_SCREEN_OFF, "Screen off");
        return out;
    }

    /** Lines as Android's simple line breaker sets `label` in `room` pixels: as many words on a line as fit, a word
     *  wider than the room on its own (where it would be cut). */
    static List<String> greedy(String label, float size, float room) {
        List<String> lines = new ArrayList<>();
        String line = "";
        for (String word : label.trim().split(" +")) {
            String longer = line.isEmpty() ? word : line + " " + word;
            if (line.isEmpty() || WIDE.width(longer, size) <= room) line = longer;
            else { lines.add(line); line = word; }
        }
        lines.add(line);
        return lines;
    }

    /** Safety kept on top of {@link #WIDE} when checking a fit: every line at least this share narrower than its room. */
    static final float TEST_MARGIN = 0.03f;

    static void labelsFit() throws IOException {
        // Lines: broken between words only, the widest line as narrow as it gets.
        require(Arrays.equals(LowerManualPager.labelLines("Screen off", 20f, 2, WIDE), new String[]{"Screen", "off"}), "two words, two lines");
        require(Arrays.equals(LowerManualPager.labelLines("Achievements", 20f, 2, WIDE), new String[]{"Achievements"}), "never inside a word");
        require(Arrays.equals(LowerManualPager.labelLines("About the game", 20f, 2, WIDE), new String[]{"About", "the game"}), "the narrowest break");
        require(Arrays.equals(LowerManualPager.labelLines("Screen off", 20f, 1, WIDE), new String[]{"Screen off"}), "one line when asked");
        require(LowerManualPager.labelWidth("Achievements", 20f, 2, WIDE) > WIDE.width("Achievements", 20f), "slack on top");

        // Widths: equal tiles where every label fits an equal share; a longer label wider, never less than needed.
        require(Arrays.equals(LowerManualPager.share(new int[]{10, 10, 10}, 90), new int[]{30, 30, 30}), "equal tiles");
        require(Arrays.equals(LowerManualPager.share(new int[]{10, 10, 50}, 90), new int[]{20, 20, 50}), "long label wider");
        require(Arrays.equals(LowerManualPager.share(new int[]{10, 45, 50}, 120), new int[]{25, 45, 50}), "two long labels");
        require(Arrays.equals(LowerManualPager.share(new int[]{40, 40, 50}, 90), new int[]{40, 40, 50}), "too wide: what they need");
        require(LowerManualPager.share(new int[0], 90).length == 0, "no tiles");

        // Every shipped language on the lower screens the companion runs on (the Retroid Pocket Duo's 1280x960, square
        // 720x720, 1920x1080 either way), at every density up to the largest unit the view allows on that panel.
        List<String> names = new ArrayList<>();
        List<String[]> languages = languages(names);
        int[][] screens = {{1280, 960}, {720, 720}, {1920, 1080}, {1080, 1920}};
        float[] densities = {1f, 1.5f, 2f, 2.625f, 3f, 4f};
        StringBuilder smallest = new StringBuilder();
        for (int[] screen : screens) {
            int w = screen[0], h = screen[1];
            float leastTile = Float.MAX_VALUE, leastBar = Float.MAX_VALUE;
            for (float density : densities) {
                float u = LowerManualPager.unit(density, w, h);
                for (int l = 0; l < languages.size(); l++) {
                    String[] words = languages.get(l);
                    String where = names.get(l) + " " + w + "x" + h + " density " + density + ": ";
                    float tile = tilesFit(tileWords(words), w, h, u, where);
                    float bar = barFits(words, w, u, where);
                    leastTile = Math.min(leastTile, tile / u);
                    leastBar = Math.min(leastBar, bar / u);
                }
            }
            smallest.append(String.format(java.util.Locale.ROOT, " %dx%d tiles>=%.1fu bar>=%.1fu;", w, h, leastTile, leastBar));
        }
        // Where there is room nothing shrinks: English on the Duo's lower screen (320 dpi, unit 2) keeps full size tiles.
        String[] english = tileWords(LABELS);
        LowerManualPager.Fit duo = LowerManualPager.deskTiles(english, 1280, (int) (960 * (1f - LowerManualPager.DESK_PICTURE)), 2f, WIDE);
        require(duo.fits && near(duo.size, LowerManualPager.TILE_TEXT * 2f), "Duo: full size tiles " + duo.size);
        // A wide panel at unit 1: six equal tiles, as before.
        LowerManualPager.Fit roomy = LowerManualPager.deskTiles(english, 1920, 300, 1f, WIDE);
        for (int width : roomy.widths) require(width == roomy.widths[0], "roomy: equal tiles " + Arrays.toString(roomy.widths));
        // A label that can't fit even at the smallest size says so.
        LowerManualPager.Fit cramped = LowerManualPager.deskTiles(new String[]{"Supercalifragilisticexpialidocious", "Map"}, 200, 300, 2f, WIDE);
        require(!cramped.fits && near(cramped.size, LowerManualPager.TILE_TEXT_LEAST * 2f), "honest when nothing fits");
        System.out.println("labels fit" + smallest);
    }

    /** The desk's tiles with `labels` on a `w` x `h` lower screen at unit `u`, laid out as LowerManualView does: every
     *  label inside its tile on at most two lines, no word cut, all tiles within the row. Returns the text size. */
    static float tilesFit(String[] labels, int w, int h, float u, String where) {
        int rowH = (int) (h * (1f - LowerManualPager.DESK_PICTURE));
        LowerManualPager.Fit fit = LowerManualPager.deskTiles(labels, w, rowH, u, WIDE);
        require(fit.fits, where + "tiles fit " + Arrays.toString(labels));
        require(fit.size >= LowerManualPager.TILE_TEXT_LEAST * u && fit.size <= LowerManualPager.TILE_TEXT * u + 0.01f, where + "tile size in range " + fit.size);
        int margin = LowerManualPager.shrink(LowerManualPager.px(LowerManualPager.TILE_MARGIN, u), fit.scale);
        int pad = LowerManualPager.shrink(LowerManualPager.px(LowerManualPager.TILE_PAD, u), fit.scale);
        int total = 0;
        for (int i = 0; i < labels.length; i++) {
            total += fit.widths[i];
            float room = fit.widths[i] - 2 * margin - 2 * pad;
            List<String> lines = greedy(labels[i], fit.size, room / (1f + TEST_MARGIN));
            require(lines.size() <= LowerManualPager.TILE_LINES, where + "'" + labels[i] + "' on " + lines.size() + " lines in " + room + " px at " + fit.size + " px");
            for (String line : lines) {
                require(WIDE.width(line, fit.size) * (1f + TEST_MARGIN) <= room, where + "'" + line + "' cut: " + WIDE.width(line, fit.size) + " px of text in " + room + " px at " + fit.size + " px");
            }
            float inside = rowH - LowerManualPager.px(LowerManualPager.TILE_ROW_TOP, u) - LowerManualPager.px(LowerManualPager.TILE_ROW_BOTTOM, u)
                - 2 * LowerManualPager.px(LowerManualPager.TILE_PAD_V, u);
            require(lines.size() * fit.size * 1.2f <= inside, where + "'" + labels[i] + "' taller than its tile");
        }
        require(total <= w - 2 * LowerManualPager.px(LowerManualPager.TILE_ROW_SIDE, u), where + "tiles within the row " + total);
        return fit.size;
    }

    /** The reading bar (Back, the five tabs, Next) for `words` on a `w` wide screen at unit `u`, laid out as
     *  LowerManualView does: on one line, nothing cut and nothing scrolled away. Returns the text size. */
    static float barFits(String[] words, int w, float u, String where) {
        String back = "← " + LowerManualPager.word(words, LowerManualPager.W_BACK, "Desk");
        String[] tabs = Arrays.copyOf(tileWords(words), LowerManualPager.TABS);
        String next = "Next ▸";
        LowerManualPager.Fit fit = LowerManualPager.readingBar(back, tabs, next, w, u, WIDE);
        require(fit.fits, where + "bar fits");
        require(fit.size >= LowerManualPager.BAR_TEXT_LEAST * u && fit.size <= LowerManualPager.BAR_TEXT * u + 0.01f, where + "bar size in range " + fit.size);
        float k = fit.scale;
        int pad = LowerManualPager.shrink(LowerManualPager.px(LowerManualPager.BUTTON_PAD, u), k);
        int least = LowerManualPager.shrink(LowerManualPager.px(LowerManualPager.BUTTON_LEAST, u), k);
        float total = 2 * LowerManualPager.px(LowerManualPager.BAR_SIDE, u) + 2 * LowerManualPager.shrink(LowerManualPager.px(LowerManualPager.BAR_GAP, u), k)
            + (tabs.length - 1) * LowerManualPager.shrink(LowerManualPager.px(LowerManualPager.TAB_GAP, u), k);
        List<String> all = new ArrayList<>(Arrays.asList(tabs));
        all.add(0, back);
        all.add(next);
        for (String label : all) total += Math.max((float) Math.ceil(WIDE.width(label, fit.size) * (1f + TEST_MARGIN)) + 2 * pad, least);
        require(total <= w, where + "bar " + total + " px wide on a " + w + " px screen at " + fit.size + " px");
        return fit.size;
    }

    static void cache() {
        final List<String> released = new ArrayList<>();
        LowerManualPager.PageCache<String> cache = new LowerManualPager.PageCache<>(LowerManualPager.CACHE_PAGES, released::add);
        cache.put(4, "p4");
        cache.put(5, "p5");
        cache.put(3, "p3");
        require(cache.size() == 3 && released.isEmpty(), "three held");
        require("p4".equals(cache.get(4)), "get");
        cache.put(6, "p6"); // least recently used is 5 (4 was just read)
        require(released.equals(Arrays.asList("p5")) && !cache.has(5) && cache.has(4) && cache.size() == 3, "LRU evicts " + released);
        cache.put(6, "p6b");
        require(released.equals(Arrays.asList("p5", "p6")) && "p6b".equals(cache.get(6)), "replaced page released");
        cache.put(6, "p6b");
        require(released.size() == 2, "same value not released");
        cache.retain(LowerManualPager.keepPages(6, 24));
        require(cache.size() == 1 && cache.has(6) && released.containsAll(Arrays.asList("p3", "p4")), "retain neighbours " + released);
        cache.clear();
        require(cache.size() == 0 && released.contains("p6b") && released.size() == 5, "clear releases all");
        for (int page = 0; page < 40; page++) {
            cache.put(page, "q" + page);
            cache.retain(LowerManualPager.keepPages(page, 40));
            require(cache.size() <= LowerManualPager.CACHE_PAGES, "never more than three");
        }
    }

    static void pinchZoomAndViewportRoundtrip() {
        require(near(LowerManualPager.clampZoom(0.4f), 1.0f), "clamp below min");
        require(near(LowerManualPager.clampZoom(9.5f), 4.0f), "clamp above max");
        require(near(LowerManualPager.clampZoom(Float.NaN), 1.0f), "NaN falls back to 1x");
        require(near(LowerManualPager.clampZoom(Float.POSITIVE_INFINITY), 1.0f), "Inf falls back to 1x");
        require("2.5x".equals(LowerManualPager.zoomLabel(2.5f)), "zoom label");

        // Continuous pinch-to-zoom keeps the focal pixel pinned in place.
        float fitW = 1000f, viewW = 1000f;
        float off1 = 0f;
        float focalX = 720f;
        float z1 = 1.0f, z2 = 2.4f;
        float off2 = LowerManualPager.pinchOffset(focalX, off1, z1, z2, fitW, viewW);
        // Image coord under focal before: (720 - 0) / 1.0 = 720. After: off2 + 720 * 2.4 should equal focalX (when unclamped).
        float focalAfter = off2 + 720f * z2;
        require(Math.abs(focalAfter - focalX) < 1.0f, "pinch keeps focal point pinned: " + focalAfter + " vs " + focalX);

        // Schema v2 normalized viewport roundtrip across 1920x1080 -> 1024x768.
        int zm = LowerManualPager.zoomToMilli(2.75f);
        require(zm == 2750, "zoomToMilli");
        require(near(LowerManualPager.milliToZoom(zm), 2.75f), "milliToZoom");
        require(near(LowerManualPager.milliToZoom(0), 1.0f), "zero milli zoom -> 1.0");

        float content1920 = 1920f * 2.5f;
        float off1920 = -1800f;
        int panMilli = LowerManualPager.panToMilli(off1920, content1920, 1920f);
        require(panMilli > 500 && panMilli < 1000, "normalized pan center: " + panMilli);
        float restored1024 = LowerManualPager.milliToPan(panMilli, 1024f * 2.5f, 1024f);
        int panMilliAgain = LowerManualPager.panToMilli(restored1024, 1024f * 2.5f, 1024f);
        require(Math.abs(panMilli - panMilliAgain) <= 2, "cross-resolution pan roundtrip: " + panMilli + " vs " + panMilliAgain);
    }

    static void multiMapAndSharedPaths() throws IOException {
        File dir = Files.createTempDirectory("lower-maps").toFile();
        File shared = new File(dir, "_shared");
        shared.mkdirs();
        File m1 = new File(dir, "Emerald_Overworld.png");
        File m2 = new File(shared, "Type_Chart.png");
        File missing = new File(dir, "missing.png");
        write(m1, new byte[]{1, 2, 3});
        write(m2, new byte[]{4, 5, 6});

        String list = m1.getPath() + "\n" + m2.getPath() + "\n" + missing.getPath() + "\n" + m1.getPath();
        String[] paths = LowerManualPager.splitPaths(list, m1.getPath());
        require(paths.length == 2, "deduplicates and skips missing: " + paths.length);
        require(paths[0].equals(m1.getPath()) && paths[1].equals(m2.getPath()), "preserves priority order");
        require(!LowerManualPager.isSharedPath(paths[0]) && LowerManualPager.isSharedPath(paths[1]), "detects _shared");
        require("Emerald Overworld".equals(LowerManualPager.fileLabel(paths[0])), "clean label: " + LowerManualPager.fileLabel(paths[0]));
        require("Type Chart (Shared)".equals(LowerManualPager.fileLabel(paths[1])), "shared label: " + LowerManualPager.fileLabel(paths[1]));
        require(LowerManualPager.itemLabel(1, paths).startsWith("2 / 2"), "multi-map label: " + LowerManualPager.itemLabel(1, paths));

        // Bounded text file reader respects MAX_GUIDE_TEXT_BYTES.
        File md = new File(dir, "walkthrough.md");
        write(md, "# Title\nHello".getBytes(java.nio.charset.StandardCharsets.UTF_8));
        String read = LowerManualPager.readTextFileBounded(md.getPath(), LowerManualPager.MAX_GUIDE_TEXT_BYTES);
        require("# Title\nHello".equals(read), "reads valid UTF-8 guide");
        require(LowerManualPager.readTextFileBounded(md.getPath(), 4) == null, "rejects oversized guide");
        require(LowerManualPager.readTextFileBounded(missing.getPath(), 1024) == null, "rejects missing guide");
    }

    static void markdownWalkthroughAndChapters() {
        String md = "# World Guide\n"
            + "\n"
            + "Intro with **bold** and `code` and [link](https://example.com).\n"
            + "## Chapter 1: Forest\n"
            + "- First item\n"
            + "> Quiet tip\n"
            + "```\n"
            + "# Not a chapter inside code\n"
            + "```\n"
            + "<!--\n"
            + "## Not a chapter inside comment\n"
            + "-->\n"
            + "| Type | Weak |\n"
            + "| --- | --- |\n"
            + "| Fire | Water |\n"
            + "## Chapter 2: Castle\n"
            + "Final line";
        LowerManualPager.WalkthroughParsed parsed = LowerManualPager.parseWalkthrough("quest.md", md);
        require(parsed.markdown, "detects markdown");
        require(parsed.sections.length == 3, "extracts only real #/## headings: " + parsed.sections.length);
        require("World Guide".equals(parsed.sections[0].title) && parsed.sections[0].sourceLine == 0, "h1 anchor");
        require("Chapter 1: Forest".equals(parsed.sections[1].title) && parsed.sections[1].sourceLine == 3, "h2 ch1 anchor");
        require("Chapter 2: Castle".equals(parsed.sections[2].title) && parsed.sections[2].sourceLine == 15, "h2 ch2 anchor");
        require(LowerManualPager.nextSectionLine(parsed.sections, 0) == 3, "next section from 0 -> 3");
        require(LowerManualPager.nextSectionLine(parsed.sections, 3) == 15, "next section from 3 -> 15");
        require(LowerManualPager.nextSectionLine(parsed.sections, 15) == -1, "no section after last");
        require(LowerManualPager.prevSectionLine(parsed.sections, 15) == 3, "prev section from 15 -> 3");
        require(LowerManualPager.prevSectionLine(parsed.sections, 0) == -1, "no section before 0");

        // Plain text keeps exact lines and no sections.
        LowerManualPager.WalkthroughParsed txt = LowerManualPager.parseWalkthrough("quest.txt", "# Not md\nLine 2");
        require(!txt.markdown && txt.sections.length == 0 && txt.lines.length == 2, "plain text preserves raw lines");
    }

    static void schemaV2BookmarkJsonRoundtrip() {
        LowerManualPager.Bookmark b = new LowerManualPager.Bookmark();
        b.tab = LowerManualPager.MAP;
        b.manualPage = 5;
        b.manualZoomMilli = 1800;
        b.manualPanXMilli = 410;
        b.manualPanYMilli = 620;
        b.mapIndex = 2;
        b.activeMap = "Type \"Chart\"_v2.png";
        b.mapZoomMilli = 2750;
        b.mapPanXMilli = 710;
        b.mapPanYMilli = 290;
        b.guideLine = 84;
        b.guideSubline = 1;
        b.activeGuide = "Emerald Quest.md";

        String json = LowerManualPager.encodeBookmarkJson(b);
        require(json.contains("\"version\":2"), "v2 schema version: " + json);
        require(json.contains("\"active_tab\":\"map\""), "active_tab encoded: " + json);

        LowerManualPager.Bookmark rt = LowerManualPager.parseBookmarkJson(json);
        require(rt.tab == LowerManualPager.MAP, "tab roundtrip");
        require(rt.manualPage == 5 && rt.manualZoomMilli == 1800 && rt.manualPanXMilli == 410 && rt.manualPanYMilli == 620, "manual view roundtrip");
        require(rt.mapIndex == 2 && "Type \"Chart\"_v2.png".equals(rt.activeMap), "escaped map name roundtrip: " + rt.activeMap);
        require(rt.mapZoomMilli == 2750 && rt.mapPanXMilli == 710 && rt.mapPanYMilli == 290, "map view roundtrip");
        require(rt.guideLine == 84 && rt.guideSubline == 1 && "Emerald Quest.md".equals(rt.activeGuide), "guide position roundtrip");

        // Corrupt / empty / out-of-range JSON never throws and clamps cleanly.
        LowerManualPager.Bookmark bad = LowerManualPager.parseBookmarkJson("{bad json");
        require(bad.tab == LowerManualPager.NONE && bad.mapZoomMilli == 1000, "corrupt JSON safe defaults");
        LowerManualPager.Bookmark clamped = LowerManualPager.parseBookmarkJson("{\"map_view\":{\"zoom_milli\":99999,\"pan_x_milli\":5000}}");
        require(clamped.mapZoomMilli == 4000 && clamped.mapPanXMilli == 1000, "out-of-range viewport clamped");
    }

    static void intentBudgetClampsHugeMapLists() {
        // 3,500 map paths of ~200 chars each (~1.4 MiB UTF-16) would exceed Android's 1 MiB Binder transaction limit.
        StringBuilder pad = new StringBuilder();
        for (int k = 0; k < 140; k++) pad.append('x');
        StringBuilder maps = new StringBuilder();
        StringBuilder guides = new StringBuilder();
        for (int i = 0; i < 3500; i++) {
            if (i > 0) {
                maps.append('\n');
                guides.append('\n');
            }
            maps.append("/storage/emulated/0/ROMs/Guides/snes/Quest_").append(i).append('_').append(pad).append(".png");
            guides.append("/storage/emulated/0/ROMs/Guides/snes/Walkthrough_").append(i).append('_').append(pad).append(".md");
        }
        String[] raw = new String[]{
            "", "", "My note", "Quest", "Description", "A: Jump", "",
            "/storage/emulated/0/ROMs/Guides/snes/Quest.png",
            maps.toString(),
            guides.toString(),
            "{\"version\":2}",
            "snes\n/roms/snes/Quest.sfc"
        };
        require(LowerManualPager.readingUtf16Bytes(raw) > 1024 * 1024, "unclamped fixture must exceed 1 MiB");
        String[] clamped = LowerManualPager.clampReadingExtras(raw);
        int totalBytes = LowerManualPager.readingUtf16Bytes(clamped);
        require(totalBytes <= LowerManualPager.MAX_READING_INTENT_BYTES, "clamped extras must stay within 128 KiB budget: " + totalBytes);
        String[] keptMaps = clamped[8].split("\n");
        require(keptMaps.length > 0 && keptMaps.length <= LowerManualPager.MAX_SPLIT_PATHS, "kept map count bounded: " + keptMaps.length);
        require(keptMaps[0].contains("Quest_0_"), "highest-priority map kept first: " + keptMaps[0]);
        for (String line : keptMaps) {
            require(line.endsWith(".png"), "map path must never be truncated mid-line: " + line);
        }
        String[] keptGuides = clamped[9].split("\n");
        require(keptGuides.length > 0 && keptGuides.length <= LowerManualPager.MAX_SPLIT_PATHS, "kept guide count bounded: " + keptGuides.length);
        for (String line : keptGuides) {
            require(line.endsWith(".md"), "guide path must never be truncated mid-line: " + line);
        }
    }

    static void intentBudgetDropsOversizedBookmarkJson() {
        // A 530,000-char ASCII `active_map` produces >1 MiB UTF-16 JSON in reading[10].
        StringBuilder bigMapName = new StringBuilder(530_000);
        for (int i = 0; i < 530_000; i++) bigMapName.append('m');
        String hugeBookmark = "{\"version\":2,\"active_map\":\"" + bigMapName + "\"}";
        String[] raw = new String[]{
            "", "", "Short note", "Quest", "Short info", "A: Jump", "",
            "/storage/emulated/0/ROMs/Guides/snes/Quest.png",
            "/storage/emulated/0/ROMs/Guides/snes/Quest.png",
            "",
            hugeBookmark,
            "snes\n/roms/snes/Quest.sfc"
        };
        require(LowerManualPager.readingUtf16Bytes(raw) > 1024 * 1024, "oversized bookmark fixture must exceed 1 MiB");
        String[] clamped = LowerManualPager.clampReadingExtras(raw);
        int totalBytes = LowerManualPager.readingUtf16Bytes(clamped);
        require(totalBytes <= LowerManualPager.MAX_READING_INTENT_BYTES,
            "oversized bookmark must not blow Binder budget: " + totalBytes);
        require(clamped[10].isEmpty(), "oversized bookmark JSON must be omitted completely, never truncated");
        require("/storage/emulated/0/ROMs/Guides/snes/Quest.png".equals(clamped[7]), "map path stays intact");

        // Even if non-list fields like title/gameKey are huge, the total budget before putExtra still holds.
        StringBuilder hugeTitle = new StringBuilder(90_000);
        for (int i = 0; i < 90_000; i++) hugeTitle.append('T');
        String[] hugeOther = new String[]{
            "", "", "", hugeTitle.toString(), "", "", "",
            "/storage/emulated/0/ROMs/Guides/snes/Quest.png",
            "", "", "{\"version\":2,\"active_tab\":\"map\"}", "snes\n/roms/snes/Quest.sfc"
        };
        String[] clampedOther = LowerManualPager.clampReadingExtras(hugeOther);
        int otherBytes = LowerManualPager.readingUtf16Bytes(clampedOther);
        require(otherBytes <= LowerManualPager.MAX_READING_INTENT_BYTES,
            "final budget must hold even for oversized non-list fields: " + otherBytes);
    }

    static void write(File file, byte[] bytes) throws IOException {
        try (FileOutputStream out = new FileOutputStream(file)) { out.write(bytes); }
    }

    static byte[] concat(byte[] a, byte[] b) {
        byte[] out = Arrays.copyOf(a, a.length + b.length);
        System.arraycopy(b, 0, out, a.length, b.length);
        return out;
    }
}
