package xyz.pocketui.app;

import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.util.ArrayList;
import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/** The rules behind {@link LowerManualView} without any Android class, so they run on the JVM
 *  (scripts/android/test/LowerManualPagerTest.java): which tabs a game has and their order, page and zoom arithmetic,
 *  how a finger's path reads (swipe, edge tap, double tap or a drag), the Guide's sections, the small page cache and
 *  how the desk's tiles and the reading bar fit their labels in every language without cutting one. */
final class LowerManualPager {
    private LowerManualPager() {}

    /** Tabs in their fixed order; {@link #NONE}: nothing to show, {@link #DESK}: the cycle's end (the calm game desk). */
    static final int NONE = -1, MANUAL = 0, MAP = 1, BOX = 2, GUIDE = 3, TROPHIES = 4, DESK = 5;
    static final int TABS = 5;
    static final String[] TAB_NAMES = {"Manual", "Map", "Box", "Guide", "Trophies"};

    /** Double tap zoom (the reading glass; a map goes further), the 1x render cap and the zoomed render cap. */
    static final float ZOOM = 2.2f, MAP_ZOOM = 3.5f;
    static final int FIT_EDGE = 1920, ZOOM_EDGE = 3840;
    /** Decode caps for pictures: a box back, and a map (larger: its details matter at 3.5x). Pixels bound memory
     *  (4 bytes each) and stay under Android's 100 MB draw limit. */
    static final int BOX_EDGE = 3072, BOX_PIXELS = 3072 * 3072, MAP_EDGE = 8192, MAP_PIXELS = 12_000_000;
    /** Pages held as 1x bitmaps: the one shown and its two neighbours. */
    static final int CACHE_PAGES = 3;

    /** What a lifted finger meant ({@link #gesture}). */
    static final int G_NONE = 0, G_NEXT = 1, G_PREV = 2, G_TAP = 3;
    /** Outer share of the page width where a single tap turns the page. */
    static final float EDGE = 0.18f;
    static final long TAP_MS = 350, DOUBLE_TAP_MS = 320;

    static boolean hasText(String text) { return text != null && !text.trim().isEmpty(); }

    /** A regular, readable, non-empty file at `path`. Never throws. */
    static boolean usableFile(String path) {
        if (!hasText(path)) return false;
        try {
            File file = new File(path);
            return file.isFile() && file.canRead() && file.length() > 0;
        } catch (SecurityException denied) {
            return false;
        }
    }

    /** A usable file whose first KiB holds the PDF header ("%PDF-"; some writers put a few bytes in front). Never throws. */
    static boolean looksLikePdf(String path) {
        if (!usableFile(path)) return false;
        byte[] head = new byte[1024];
        int n = 0;
        try (InputStream in = new FileInputStream(path)) {
            int r;
            while (n < head.length && (r = in.read(head, n, head.length - n)) > 0) n += r;
        } catch (IOException | RuntimeException failed) {
            return false;
        }
        for (int i = 0; i + 5 <= n; i++) {
            if (head[i] == '%' && head[i + 1] == 'P' && head[i + 2] == 'D' && head[i + 3] == 'F' && head[i + 4] == '-') return true;
        }
        return false;
    }

    /** A folder at `path` (a manual kept as page pictures, `001.jpg`, `002.jpg`...). Never throws. */
    static boolean isFolder(String path) {
        if (!hasText(path)) return false;
        try {
            return new File(path).isDirectory();
        } catch (SecurityException denied) {
            return false;
        }
    }

    /** Names of the pictures a manual's pages may be kept as. */
    private static final String[] PAGE_PICTURES = {".jpg", ".jpeg", ".png", ".webp"};

    /** The page pictures of a manual folder in page order (by name): usable files with a picture's name; empty for none,
     *  a file or a folder that can't be listed. Never throws. */
    static String[] pagePictures(String folder) {
        if (!isFolder(folder)) return new String[0];
        File[] all;
        try {
            all = new File(folder).listFiles();
        } catch (SecurityException denied) {
            all = null;
        }
        if (all == null) return new String[0];
        List<String> pages = new ArrayList<>();
        for (File file : all) {
            String name = file.getName().toLowerCase(java.util.Locale.ROOT);
            boolean picture = false;
            for (String end : PAGE_PICTURES) picture |= name.endsWith(end);
            if (picture && usableFile(file.getPath())) pages.add(file.getPath());
        }
        java.util.Collections.sort(pages, (a, b) -> new File(a).getName().compareToIgnoreCase(new File(b).getName()));
        return pages.toArray(new String[0]);
    }

    /** Decode step for a `w` x `h` page picture shown at `target` (a {@link #renderSize}): the largest power of two that
     *  still leaves the longest edge at or above the target's, within {@link #BOX_PIXELS}. */
    static int pageSample(int w, int h, int[] target) {
        int edge = Math.max(1, Math.max(target[0], target[1]));
        return sampleSize(w, h, 2 * edge - 1, BOX_PIXELS);
    }

    /** Label `i` of the translated words (`lower_reading::LABELS` order), or `english` when it is missing or blank. */
    static String word(String[] words, int i, String english) {
        return words != null && i >= 0 && i < words.length && hasText(words[i]) ? words[i].trim() : english;
    }

    /** `lower_reading::LABELS`: Manual, Map, Box, Guide, Achievements, Screen off, Back, Notes, Controls, About the game. */
    static final int W_MANUAL = 0, W_MAP = 1, W_BOX = 2, W_GUIDE = 3, W_ACHIEVEMENTS = 4, W_SCREEN_OFF = 5, W_BACK = 6, W_NOTES = 7, W_CONTROLS = 8, W_ABOUT = 9;
    /** The label for each tab in {@link #TAB_NAMES} order. */
    static final int[] TAB_WORDS = {W_MANUAL, W_MAP, W_BOX, W_GUIDE, W_ACHIEVEMENTS};

    /** The desk's last tile: the lower screen goes black until a tap. */
    static final int SCREEN_OFF = 6;
    /** Share of the desk's height for its picture; the tiles take the rest. */
    static final float DESK_PICTURE = 0.72f;

    /** The desk's tiles in order: every tab with content, then Screen off. */
    static int[] deskTiles(boolean[] has) {
        int[] out = new int[count(has) + 1];
        int n = 0;
        for (int tab = 0; tab < TABS; tab++) if (has[tab]) out[n++] = tab;
        out[n] = SCREEN_OFF;
        return out;
    }

    /** How far a double tap zooms on `tab`. */
    static float zoomFor(int tab) { return tab == MAP ? MAP_ZOOM : ZOOM; }

    /** `wanted` when it has content, else the first tab in the order Manual, Map, Box, Guide, Trophies that has, else NONE. */
    static int settle(int wanted, boolean[] has) {
        if (wanted >= 0 && wanted < TABS && has[wanted]) return wanted;
        for (int tab = 0; tab < TABS; tab++) if (has[tab]) return tab;
        return NONE;
    }

    /** The Switch button: the next tab with content after `current`, or DESK after the last one. */
    static int cycle(int current, boolean[] has) {
        for (int tab = Math.max(current + 1, 0); tab < TABS; tab++) if (has[tab]) return tab;
        return DESK;
    }

    static int count(boolean[] has) {
        int n = 0;
        for (boolean tab : has) if (tab) n++;
        return n;
    }

    static int clampPage(int page, int count) {
        if (count <= 0) return 0;
        return Math.max(0, Math.min(count - 1, page));
    }

    static String pageLabel(int page, int count) {
        if (count <= 0) return "";
        return "Page " + (clampPage(page, count) + 1) + " / " + count;
    }

    /** Pages worth keeping rendered around `page`: itself, then the next, then the previous (reading goes forward). */
    static int[] keepPages(int page, int count) {
        if (count <= 0) return new int[0];
        page = clampPage(page, count);
        int[] all = {page, page + 1, page - 1};
        int n = 0;
        for (int p : all) if (p >= 0 && p < count) n++;
        int[] out = new int[n];
        n = 0;
        for (int p : all) if (p >= 0 && p < count) out[n++] = p;
        return out;
    }

    /** Scale that fits a `w` x `h` picture whole into `viewW` x `viewH`. */
    static float fitScale(float w, float h, float viewW, float viewH) {
        if (!(w > 0) || !(h > 0) || !(viewW > 0) || !(viewH > 0)) return 0f;
        return Math.min(viewW / w, viewH / h);
    }

    /** How much of the desk picture may be cut at its edges so it fills its place: the playing desk is painted for this
     *  place (src/lower_deck.rs `desk_size`), so only the frame's padding is left to take up. */
    static final float DESK_CROP = 1.08f;

    /** Scale for the desk picture (`w` x `h`) in `viewW` x `viewH`: filling it, centred, when that cuts no more than
     *  {@link #DESK_CROP} off one side's length (the wall's and the table's edges, never the console in the middle);
     *  else fitted whole (an older deck file's calm picture, another shape), never cut. */
    static float deskScale(float w, float h, float viewW, float viewH) {
        float fit = fitScale(w, h, viewW, viewH);
        if (fit <= 0f) return 0f;
        float fill = Math.max(viewW / w, viewH / h);
        return fill <= fit * DESK_CROP ? fill : fit;
    }

    /** Bitmap size for a page of `pageW` x `pageH` points shown fitted in the view at `zoom`: the longest edge stays
     *  within {@link #FIT_EDGE} at 1x and {@link #ZOOM_EDGE} zoomed. Never smaller than 1 x 1. */
    static int[] renderSize(float pageW, float pageH, int viewW, int viewH, float zoom) {
        float fit = fitScale(pageW, pageH, viewW, viewH);
        if (fit <= 0f) return new int[]{1, 1};
        float z = zoom > 1f ? zoom : 1f;
        float w = pageW * fit * z, h = pageH * fit * z;
        float cap = z > 1f ? ZOOM_EDGE : FIT_EDGE;
        float longest = Math.max(w, h);
        if (longest > cap) { w = w * cap / longest; h = h * cap / longest; }
        return new int[]{Math.max(1, Math.round(w)), Math.max(1, Math.round(h))};
    }

    /** Whether pages rendered for a `oldW` x `oldH` page area need rendering again at `w` x `h`: not for small changes
     *  (the page turning row coming and going), only when the area grows or shrinks by more than an eighth. */
    static boolean rerender(int oldW, int oldH, int w, int h) {
        if (oldW <= 0 || oldH <= 0) return true;
        return Math.abs(w - oldW) * 8 > oldW || Math.abs(h - oldH) * 8 > oldH;
    }

    /** Power-of-two decode step so a `w` x `h` picture's longest edge ends at or below `maxEdge` and its pixel count at
     *  or below `maxPixels`. */
    static int sampleSize(int w, int h, int maxEdge, long maxPixels) {
        int longest = Math.max(w, h), sample = 1;
        if (w <= 0 || h <= 0 || maxEdge <= 0 || maxPixels <= 0) return 1;
        while (sample < (1 << 12) && (longest / sample > maxEdge || (long) (w / sample) * (h / sample) > maxPixels)) sample <<= 1;
        return sample;
    }

    /** Where content `size` long sits in a view `view` long: centred when it fits, else no gap at either edge. */
    static float clampPan(float offset, float size, float view) {
        if (size <= view) return (view - size) / 2f;
        return Math.max(view - size, Math.min(0f, offset));
    }

    /** One axis of a zoom change from `fromZoom` to `toZoom` centred on `tap`: the point under the finger moves to the
     *  view's middle (as far as the edges allow). `fitSize`: the content's length at 1x, `offset`: its edge now. */
    static float zoomOffset(float tap, float offset, float fromZoom, float toZoom, float fitSize, float view) {
        float at = (tap - offset) / fromZoom;
        return clampPan(view / 2f - at * toZoom, fitSize * toZoom, view);
    }

    /** What a finger lifted after `dx`, `dy` in `ms` milliseconds means. Not zoomed: a quick horizontal swipe turns the
     *  page, a tap on an outer edge too, a tap elsewhere is a {@link #G_TAP}. Zoomed the finger pans, so only a tap
     *  counts (anywhere). `slop`: how far a tap may wander. */
    static int gesture(float dx, float dy, long ms, float slop, float x, float width, boolean zoomed) {
        float ax = Math.abs(dx), ay = Math.abs(dy);
        if (ax <= slop && ay <= slop) {
            if (ms > TAP_MS * 2) return G_NONE;
            if (!zoomed && width > 0) {
                if (x < width * EDGE) return G_PREV;
                if (x > width * (1f - EDGE)) return G_NEXT;
            }
            return G_TAP;
        }
        if (zoomed) return G_NONE;
        float swipe = Math.max(slop * 3f, width * 0.08f);
        if (ax >= swipe && ax > ay * 1.5f && ms < 900) return dx < 0 ? G_NEXT : G_PREV;
        return G_NONE;
    }

    /** A second tap close enough in time and place to the first one. */
    static boolean doubleTap(long firstUp, float firstX, float firstY, long secondUp, float x, float y, float slop) {
        if (firstUp <= 0 || secondUp < firstUp || secondUp - firstUp > DOUBLE_TAP_MS) return false;
        float dx = x - firstX, dy = y - firstY;
        return dx * dx + dy * dy <= slop * slop * 4f;
    }

    /** The Guide's sections in order, each {heading, body}: Controls, Note, About; empty ones left out. */
    static List<String[]> guideSections(String controls, String note, String info) {
        List<String[]> out = new ArrayList<>();
        if (hasText(controls)) out.add(new String[]{"Controls", tidy(controls)});
        if (hasText(note)) out.add(new String[]{"Note", tidy(note)});
        if (hasText(info)) out.add(new String[]{"About", tidy(info)});
        return out;
    }

    /** Controls as one mapping a line: a single line written "A -> B / B -> Y" with middle dots (U+00B7) is split at them. */
    static String controlLines(String controls) {
        String t = tidy(controls);
        if (t.contains("\n") || t.indexOf('\u00b7') < 0) return t;
        StringBuilder out = new StringBuilder();
        for (String part : t.split("\u00b7")) {
            String line = part.trim();
            if (line.isEmpty()) continue;
            if (out.length() > 0) out.append('\n');
            out.append(line);
        }
        return out.toString();
    }

    /** Text as typed, without outer blank lines, Windows line ends or runs of more than one empty line. */
    static String tidy(String text) {
        if (text == null) return "";
        String t = text.replace("\r\n", "\n").replace('\r', '\n').trim();
        while (t.contains("\n\n\n")) t = t.replace("\n\n\n", "\n\n");
        return t;
    }

    // ---- labels that always fit: the desk's tiles and the reading bar

    /** The size unit of the view: the density, held down on small panels (a 640x480 lower screen) so the bar still fits. */
    static float unit(float density, int widthPixels, int heightPixels) {
        return Math.max(0.75f, Math.min(density, Math.min(widthPixels, heightPixels) / 320f));
    }

    /** `units` in pixels at unit `u`. */
    static int px(float units, float u) { return Math.round(units * u); }

    /** `pixels` shrunk with the text by `scale`, rounded down so the room it leaves never ends up smaller than reckoned. */
    static int shrink(int pixels, float scale) { return (int) Math.floor(pixels * scale); }

    /** The width of `text` set at `size` pixels in the label's typeface (Paint.measureText on Android). */
    interface Measure { float width(String text, float size); }

    /** Room kept beside every measured line: a share of its width plus one pixel, so rounding and hinting never clip. */
    static final float FIT_SLACK = 0.06f;
    /** Height of a line of label text as a share of its size (the typeface's ascent and descent, rounded up). */
    static final float LINE_HEIGHT = 1.25f;
    /** Smallest step the text size is taken down by while fitting, in pixels. */
    static final float FIT_STEP = 0.25f;

    /** The desk's tiles in units: label size (largest, smallest), lines, the row's padding, each tile's margin and padding. */
    static final float TILE_TEXT = 17f, TILE_TEXT_LEAST = 7f;
    static final int TILE_LINES = 2;
    static final float TILE_ROW_SIDE = 12f, TILE_ROW_TOP = 6f, TILE_ROW_BOTTOM = 14f;
    static final float TILE_MARGIN = 5f, TILE_PAD = 6f, TILE_PAD_V = 4f;
    /** The reading bar in units: label size (largest, smallest), the bar's side padding, a button's side padding and least
     *  width, the gap between tabs and the gap before the tabs and before Next. */
    static final float BAR_TEXT = 15f, BAR_TEXT_LEAST = 5f;
    static final float BAR_SIDE = 10f, BUTTON_PAD = 14f, BUTTON_LEAST = 56f, TAB_GAP = 8f, BAR_GAP = 10f;

    /** A row of labels fitted: the text size they share, the share of full size it is (padding and gaps shrink by the same
     *  share), each label's width in pixels including its own padding and margins, and whether all of it fits. */
    static final class Fit {
        final float size, scale;
        final int[] widths;
        final boolean fits;

        Fit(float size, float scale, int[] widths, boolean fits) {
            this.size = size;
            this.scale = scale;
            this.widths = widths;
            this.fits = fits;
        }
    }

    /** `label` broken into at most `lines` lines (one or two) between words, never inside one, so that its widest line
     *  at `size` is as narrow as it gets. */
    static String[] labelLines(String label, float size, int lines, Measure measure) {
        String text = label == null ? "" : label.trim();
        String[] words = text.split(" +");
        String[] best = {text};
        if (lines < 2 || words.length < 2) return best;
        float widest = measure.width(text, size);
        for (int i = 1; i < words.length; i++) {
            String first = join(words, 0, i), second = join(words, i, words.length);
            float w = Math.max(measure.width(first, size), measure.width(second, size));
            if (w < widest) {
                widest = w;
                best = new String[]{first, second};
            }
        }
        return best;
    }

    private static String join(String[] words, int from, int to) {
        StringBuilder out = new StringBuilder();
        for (int i = from; i < to; i++) {
            if (i > from) out.append(' ');
            out.append(words[i]);
        }
        return out.toString();
    }

    /** The width `label` needs at `size` on at most `lines` lines ({@link #labelLines}), with {@link #FIT_SLACK}. */
    static float labelWidth(String label, float size, int lines, Measure measure) {
        float widest = 0f;
        for (String line : labelLines(label, size, lines, measure)) widest = Math.max(widest, measure.width(line, size));
        return widest * (1f + FIT_SLACK) + 1f;
    }

    /** The largest text size up to `maxSize` (not below `minSize`) at which `labels` fit side by side in `width` pixels:
     *  each on at most `lines` lines broken between words, beside it `chrome` pixels of padding and margins and at least
     *  `least` pixels wide in all, `gaps` pixels between them in all; chrome, least and gaps are at full size and shrink
     *  with the text. Every label's lines fit `height` pixels (Float.MAX_VALUE: any). At `minSize` it may still not fit
     *  (`fits` false). */
    static Fit fitRow(String[] labels, int lines, float width, float height, float chrome, float least, float gaps,
                      float maxSize, float minSize, Measure measure) {
        float top = Math.max(minSize, Math.min(maxSize, height / (Math.max(1, lines) * LINE_HEIGHT)));
        int[] need = new int[labels.length];
        for (float size = top; ; size = Math.max(minSize, size - FIT_STEP)) {
            float scale = maxSize > 0f ? size / maxSize : 1f;
            float total = gaps * scale;
            for (int i = 0; i < labels.length; i++) {
                float w = Math.max(labelWidth(labels[i], size, lines, measure) + chrome * scale, least * scale);
                need[i] = (int) Math.ceil(w);
                total += need[i];
            }
            boolean fits = total <= width && size * Math.max(1, lines) * LINE_HEIGHT <= height;
            if (fits || size <= minSize) return new Fit(size, scale, need, fits);
        }
    }

    /** Widths for tiles that need `need` pixels each in a row `width` wide: as equal as the row allows (every tile the
     *  same width when each label fits that share), a tile with a longer label wider, never narrower than it needs. */
    static int[] share(int[] need, int width) {
        int n = need.length;
        if (n == 0) return new int[0];
        int sum = 0;
        for (int w : need) sum += w;
        if (sum >= width) return need.clone();
        // The tiles that need more than an equal share keep what they need; the rest share what is left.
        boolean[] own = new boolean[n];
        int even = width / n;
        for (boolean changed = true; changed; ) {
            changed = false;
            int left = width, shared = 0;
            for (int i = 0; i < n; i++) {
                if (own[i]) left -= need[i]; else shared++;
            }
            even = shared > 0 ? left / shared : 0;
            for (int i = 0; i < n; i++) {
                if (!own[i] && need[i] > even) { own[i] = true; changed = true; }
            }
        }
        int[] out = new int[n];
        for (int i = 0; i < n; i++) out[i] = own[i] ? need[i] : even;
        return out;
    }

    /** The desk's tiles with `labels` in a tile row `rowWidth` x `rowHeight` pixels at unit `u`: one text size for all of
     *  them, the widths from {@link #share} (each including its margins). */
    static Fit deskTiles(String[] labels, int rowWidth, int rowHeight, float u, Measure measure) {
        float width = rowWidth - 2 * px(TILE_ROW_SIDE, u);
        float height = rowHeight > 0
            ? rowHeight - px(TILE_ROW_TOP, u) - px(TILE_ROW_BOTTOM, u) - 2 * px(TILE_PAD_V, u)
            : Float.MAX_VALUE;
        float chrome = 2 * px(TILE_MARGIN, u) + 2 * px(TILE_PAD, u);
        Fit fit = fitRow(labels, TILE_LINES, width, height, chrome, 0f, 0f, TILE_TEXT * u, TILE_TEXT_LEAST * u, measure);
        return new Fit(fit.size, fit.scale, share(fit.widths, (int) width), fit.fits);
    }

    /** The reading bar on one line in `barWidth` pixels at unit `u`: Back (`back`, null when hidden), the tabs shown
     *  (`tabs`) and Next (`next`, null when hidden). One text size for all; widths in that order. */
    static Fit readingBar(String back, String[] tabs, String next, int barWidth, float u, Measure measure) {
        List<String> labels = new ArrayList<>();
        if (back != null) labels.add(back);
        for (String tab : tabs) labels.add(tab);
        if (next != null) labels.add(next);
        float gaps = px(BAR_GAP, u) + (next != null ? px(BAR_GAP, u) : 0) + Math.max(0, tabs.length - 1) * px(TAB_GAP, u);
        return fitRow(labels.toArray(new String[0]), 1, barWidth - 2 * px(BAR_SIDE, u), Float.MAX_VALUE,
            2 * px(BUTTON_PAD, u), px(BUTTON_LEAST, u), gaps, BAR_TEXT * u, BAR_TEXT_LEAST * u, measure);
    }

    /** Releases what leaves the cache. */
    interface Release<T> { void release(T value); }

    /** At most `max` pages, least recently used goes first; everything that leaves goes through `release`. */
    static final class PageCache<T> {
        private final int max;
        private final Release<T> release;
        private final LinkedHashMap<Integer, T> map = new LinkedHashMap<>(8, 0.75f, true);

        PageCache(int max, Release<T> release) { this.max = Math.max(1, max); this.release = release; }

        T get(int page) { return map.get(page); }
        boolean has(int page) { return map.containsKey(page); }
        int size() { return map.size(); }

        void put(int page, T value) {
            T old = map.put(page, value);
            if (old != null && old != value) release.release(old);
            while (map.size() > max) {
                Iterator<Map.Entry<Integer, T>> it = map.entrySet().iterator();
                Map.Entry<Integer, T> eldest = it.next();
                it.remove();
                release.release(eldest.getValue());
            }
        }

        /** Drops every page not in `keep`. */
        void retain(int[] keep) {
            Iterator<Map.Entry<Integer, T>> it = map.entrySet().iterator();
            while (it.hasNext()) {
                Map.Entry<Integer, T> e = it.next();
                boolean kept = false;
                for (int p : keep) if (p == e.getKey()) { kept = true; break; }
                if (!kept) { it.remove(); release.release(e.getValue()); }
            }
        }

        void clear() {
            List<T> values = new ArrayList<>(map.values());
            map.clear();
            for (T value : values) release.release(value);
        }
    }
}
