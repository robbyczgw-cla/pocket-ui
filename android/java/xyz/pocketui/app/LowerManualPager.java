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

    /** Double tap zoom (the reading glass; a map goes further), continuous pinch bounds, and render caps. */
    static final float ZOOM_MIN = 1.0f, ZOOM_MAX = 4.0f;
    static final float ZOOM = 2.2f, MAP_ZOOM = 3.5f;
    static final int FIT_EDGE = 1920, ZOOM_EDGE = 3840;
    /** Decode caps for pictures: a box back, and a map (larger: its details matter at 3.5x). Pixels bound memory
     *  (4 bytes each) and stay under Android's 100 MB draw limit. */
    static final int BOX_EDGE = 3072, BOX_PIXELS = 3072 * 3072, MAP_EDGE = 8192, MAP_PIXELS = 12_000_000;
    /** Pages held as 1x bitmaps: the one shown and its two neighbours. */
    static final int CACHE_PAGES = 3;
    /** Bounded decoded map cache size (2 images max, protects RAM alongside emulator). */
    static final int MAP_CACHE_MAX = 2;
    /** Maximum walkthrough text/Markdown bytes read off disk on the worker thread (1 MiB). */
    static final int MAX_GUIDE_TEXT_BYTES = 1 << 20;
    /** Touch idle delay before debounced Schema v2 bookmarks flush over JNI (1.5 seconds). */
    static final long BOOKMARK_DEBOUNCE_MS = 1500L;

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

    /** `lower_reading::LABELS`: Manual, Map, Box, Guide, Achievements, Screen off, Back, Notes, Controls, About the game,
     *  Walkthrough, Prev section, Next section. */
    static final int W_MANUAL = 0, W_MAP = 1, W_BOX = 2, W_GUIDE = 3, W_ACHIEVEMENTS = 4, W_SCREEN_OFF = 5, W_BACK = 6,
        W_NOTES = 7, W_CONTROLS = 8, W_ABOUT = 9, W_WALKTHROUGH = 10, W_PREV_SEC = 11, W_NEXT_SEC = 12;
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

    /** Clamps a continuous pinch/step zoom multiplier into {@link #ZOOM_MIN}..={@link #ZOOM_MAX}. */
    static float clampZoom(float zoom) {
        if (Float.isNaN(zoom) || Float.isInfinite(zoom)) return ZOOM_MIN;
        return Math.max(ZOOM_MIN, Math.min(ZOOM_MAX, zoom));
    }

    /** One axis of continuous pinch-to-zoom around `focal`: keeps the exact image pixel under the pinch focal point
     *  pinned in place while clamping pan edges so no empty margin appears. */
    static float pinchOffset(float focal, float offset, float fromZoom, float toZoom, float fitSize, float view) {
        float fz = fromZoom > 0f && !Float.isNaN(fromZoom) ? fromZoom : ZOOM_MIN;
        float tz = clampZoom(toZoom);
        float at = (focal - offset) / fz;
        return clampPan(focal - at * tz, fitSize * tz, view);
    }

    /** Formats a zoom multiplier for the lower control bar (e.g. "2.5x"). */
    static String zoomLabel(float zoom) {
        return String.format(java.util.Locale.ROOT, "%.1fx", clampZoom(zoom));
    }

    /** Converts zoom (`1.0..=4.0`) into Schema v2 per-mille (`1000..=4000`). */
    static int zoomToMilli(float zoom) {
        return Math.round(clampZoom(zoom) * 1000f);
    }

    /** Converts Schema v2 zoom per-mille (`0` or `1000..=4000`) back into `1.0..=4.0`. */
    static float milliToZoom(int milli) {
        if (milli <= 0) return ZOOM_MIN;
        return clampZoom(milli / 1000f);
    }

    /** Converts screen-space offset into resolution-independent Schema v2 normalized pan center (`0..=1000`). */
    static int panToMilli(float offset, float contentSize, float view) {
        if (!(contentSize > 0f) || Float.isNaN(offset) || Float.isInfinite(offset)) return 500;
        float norm = (view * 0.5f - offset) / contentSize;
        if (Float.isNaN(norm) || Float.isInfinite(norm)) return 500;
        float clamped = Math.max(0f, Math.min(1f, norm));
        return Math.round(clamped * 1000f);
    }

    /** Restores a screen-space offset from Schema v2 normalized pan center (`0..=1000`), clamped to viewport edges. */
    static float milliToPan(int panMilli, float contentSize, float view) {
        int clamped = Math.max(0, Math.min(1000, panMilli));
        float norm = clamped / 1000f;
        return clampPan(view * 0.5f - norm * contentSize, contentSize, view);
    }

    // ---- multi-map & walkthrough file path helpers (zero Binder bloat)

    /** Hard total UTF-16 byte ceiling for all lower-reading Intent extras combined (128 KiB; 8x under 1 MiB Binder cap). */
    static final int MAX_READING_INTENT_BYTES = 128 * 1024;
    /** Per-list UTF-16 byte ceiling for newline-separated `lowerMaps` and `lowerGuideFiles`. */
    static final int MAX_PATH_LIST_BYTES = 32 * 1024;
    /** Hard UTF-16 byte ceiling for the `lowerBookmark` JSON extra; larger JSON is omitted completely, never truncated. */
    static final int MAX_BOOKMARK_INTENT_BYTES = 8 * 1024;
    /** Upper bound on parsed path entries in a single map/guide switcher. */
    static final int MAX_SPLIT_PATHS = 64;

    private static int utf16Bytes(String s) {
        return s == null ? 0 : s.length() * 2;
    }

    private static String trimUtf16Bytes(String s, int maxUtf16Bytes) {
        if (s == null || maxUtf16Bytes <= 0) return "";
        if (utf16Bytes(s) <= maxUtf16Bytes) return s;
        int keepChars = maxUtf16Bytes / 2;
        if (keepChars > 0 && Character.isHighSurrogate(s.charAt(keepChars - 1))) keepChars--;
        return s.substring(0, keepChars);
    }

    /** Trims a newline-separated path list to fit within `maxUtf16Bytes` on whole-line boundaries (never mid-path). */
    static String clampPathList(String newlineList, int maxUtf16Bytes) {
        if (!hasText(newlineList) || maxUtf16Bytes <= 0) return "";
        StringBuilder out = new StringBuilder();
        int used = 0;
        int count = 0;
        for (String line : newlineList.split("\n")) {
            String p = line.trim();
            if (p.isEmpty()) continue;
            if (count >= MAX_SPLIT_PATHS) break;
            int sep = out.length() == 0 ? 0 : 2;
            int add = sep + utf16Bytes(p);
            if (used + add > maxUtf16Bytes) break;
            if (out.length() > 0) out.append('\n');
            out.append(p);
            used += add;
            count++;
        }
        return out.toString();
    }

    /** Total UTF-16 byte size of a `PlayerSecond.READING` extras array. */
    static int readingUtf16Bytes(String[] reading) {
        if (reading == null) return 0;
        int total = 0;
        for (String s : reading) total += utf16Bytes(s);
        return total;
    }

    /**
     * Enforces {@link #MAX_READING_INTENT_BYTES} across all `PlayerSecond.READING` extras before putting them into
     * an Android launch {@code Intent} (indices: 0=manual, 1=boxBack, 2=note, 3=title, 4=info, 5=controls,
     * 6=achievements, 7=map, 8=maps, 9=guideFiles, 10=bookmark, 11=gameKey).
     * Oversized bookmark JSON is omitted completely rather than truncated mid-object.
     */
    static String[] clampReadingExtras(String[] reading) {
        if (reading == null) return null;
        String[] out = new String[reading.length];
        for (int i = 0; i < reading.length; i++) out[i] = reading[i] == null ? "" : reading[i];
        if (out.length > 8) out[8] = clampPathList(out[8], MAX_PATH_LIST_BYTES);
        if (out.length > 9) out[9] = clampPathList(out[9], MAX_PATH_LIST_BYTES);
        if (out.length > 10 && utf16Bytes(out[10]) > MAX_BOOKMARK_INTENT_BYTES) out[10] = "";
        int[] listOrder = new int[]{9, 8};
        for (int idx : listOrder) {
            int total = readingUtf16Bytes(out);
            if (total <= MAX_READING_INTENT_BYTES) return out;
            if (idx < out.length) {
                int excess = total - MAX_READING_INTENT_BYTES;
                int keep = Math.max(0, utf16Bytes(out[idx]) - excess);
                out[idx] = clampPathList(out[idx], keep);
            }
        }
        int[] textOrder = new int[]{6, 4, 5, 2};
        for (int idx : textOrder) {
            int total = readingUtf16Bytes(out);
            if (total <= MAX_READING_INTENT_BYTES) return out;
            if (idx < out.length) {
                int excess = total - MAX_READING_INTENT_BYTES;
                int keep = Math.max(0, utf16Bytes(out[idx]) - excess);
                out[idx] = trimUtf16Bytes(out[idx], keep);
            }
        }
        // Omit bookmark JSON completely if total still exceeds the hard Binder budget (never slice JSON).
        if (out.length > 10 && readingUtf16Bytes(out) > MAX_READING_INTENT_BYTES) {
            out[10] = "";
        }
        // Final safety pass before putExtra so the total budget is guaranteed across every remaining field.
        if (out.length > 3 && readingUtf16Bytes(out) > MAX_READING_INTENT_BYTES) {
            int excess = readingUtf16Bytes(out) - MAX_READING_INTENT_BYTES;
            out[3] = trimUtf16Bytes(out[3], Math.max(0, utf16Bytes(out[3]) - excess));
        }
        int[] dropOrder = new int[]{1, 0, 7, 11};
        for (int idx : dropOrder) {
            if (readingUtf16Bytes(out) <= MAX_READING_INTENT_BYTES) return out;
            if (idx < out.length) out[idx] = "";
        }
        for (int idx = out.length - 1; idx >= 0 && readingUtf16Bytes(out) > MAX_READING_INTENT_BYTES; idx--) {
            out[idx] = "";
        }
        return out;
    }

    /** Splits a newline-separated list of file paths (plus optional single fallback) into deduplicated usable files. */
    static String[] splitPaths(String newlineList, String fallbackSingle) {
        List<String> out = new ArrayList<>();
        if (hasText(newlineList)) {
            for (String line : newlineList.split("\n")) {
                if (out.size() >= MAX_SPLIT_PATHS) break;
                String p = line.trim();
                if (usableFile(p) && !out.contains(p)) out.add(p);
            }
        }
        if (hasText(fallbackSingle)) {
            String p = fallbackSingle.trim();
            if (usableFile(p) && !out.contains(p)) {
                if (out.size() >= MAX_SPLIT_PATHS) out.remove(out.size() - 1);
                out.add(0, p);
            }
        }
        return out.toArray(new String[0]);
    }

    /** True when `path` lives inside a shared `_shared/` reference folder. */
    static boolean isSharedPath(String path) {
        if (!hasText(path)) return false;
        String norm = path.replace('\\', '/').toLowerCase(java.util.Locale.ROOT);
        return norm.contains("/_shared/") || norm.startsWith("_shared/");
    }

    /** Clean human-readable label for a map or guide file path (without extension; tags `_shared/` reference charts). */
    static String fileLabel(String path) {
        if (!hasText(path)) return "";
        String name = new File(path).getName();
        int dot = name.lastIndexOf('.');
        String stem = dot > 0 ? name.substring(0, dot) : name;
        String clean = stem.replace('_', ' ').trim();
        return isSharedPath(path) ? clean + " (Shared)" : clean;
    }

    /** Switcher label for multi-map or multi-guide rows (e.g. "2 / 4 \u00b7 Type Chart (Shared)"). */
    static String itemLabel(int index, String[] paths) {
        if (paths == null || paths.length == 0) return "";
        int i = clampPage(index, paths.length);
        String name = fileLabel(paths[i]);
        if (paths.length == 1) return name;
        return (i + 1) + " / " + paths.length + " \u00b7 " + name;
    }

    /** Reads a UTF-8 text or Markdown guide file bounded to `maxBytes` (returns null if unreadable or oversized). */
    static String readTextFileBounded(String path, int maxBytes) {
        if (!usableFile(path) || maxBytes <= 0) return null;
        File f = new File(path);
        if (f.length() > maxBytes) return null;
        byte[] buf = new byte[(int) Math.min(f.length(), maxBytes)];
        int total = 0;
        try (InputStream in = new FileInputStream(f)) {
            int r;
            while (total < buf.length && (r = in.read(buf, total, buf.length - total)) > 0) total += r;
        } catch (IOException | RuntimeException failed) {
            return null;
        }
        return new String(buf, 0, total, java.nio.charset.StandardCharsets.UTF_8);
    }

    // ---- walkthrough Markdown / plain-text parser & chapter anchors

    static final int KIND_BODY = 0, KIND_H1 = 1, KIND_H2 = 2, KIND_H3 = 3, KIND_BULLET = 4,
        KIND_QUOTE = 5, KIND_CODE = 6, KIND_TABLE_HEAD = 7, KIND_TABLE_ROW = 8, KIND_RULE = 9;

    static final class Heading {
        final int level;
        final int sourceLine;
        final String title;
        Heading(int level, int sourceLine, String title) {
            this.level = level;
            this.sourceLine = sourceLine;
            this.title = title;
        }
    }

    static final class WalkthroughLine {
        final int sourceLine;
        final int kind;
        final String text;
        WalkthroughLine(int sourceLine, int kind, String text) {
            this.sourceLine = sourceLine;
            this.kind = kind;
            this.text = text;
        }
    }

    static final class WalkthroughParsed {
        final boolean markdown;
        final WalkthroughLine[] lines;
        final Heading[] sections;
        final int totalSourceLines;
        WalkthroughParsed(boolean markdown, WalkthroughLine[] lines, Heading[] sections, int totalSourceLines) {
            this.markdown = markdown;
            this.lines = lines;
            this.sections = sections;
            this.totalSourceLines = totalSourceLines;
        }
    }

    /** Parses a `.md` or `.txt` walkthrough file into structured display lines and `#`/`##` chapter anchors
     *  mapped back to exact 0-based logical source lines. */
    static WalkthroughParsed parseWalkthrough(String path, String text) {
        String norm = text == null ? "" : text.replace("\r\n", "\n").replace('\r', '\n');
        String[] raw = norm.split("\n", -1);
        boolean isMd = path != null && path.toLowerCase(java.util.Locale.ROOT).endsWith(".md");
        List<WalkthroughLine> out = new ArrayList<>(raw.length);
        List<Heading> sections = new ArrayList<>();
        if (!isMd) {
            for (int i = 0; i < raw.length; i++) {
                out.add(new WalkthroughLine(i, KIND_BODY, raw[i]));
            }
            return new WalkthroughParsed(false, out.toArray(new WalkthroughLine[0]), new Heading[0], raw.length);
        }

        boolean inFence = false;
        boolean inComment = false;
        boolean nextTableBody = false;
        for (int i = 0; i < raw.length; i++) {
            String line = raw[i];
            String trimmed = line.trim();
            if (!inComment && trimmed.startsWith("```")) {
                inFence = !inFence;
                nextTableBody = false;
                continue;
            }
            if (inFence) {
                out.add(new WalkthroughLine(i, KIND_CODE, line));
                continue;
            }
            if (inComment) {
                if (trimmed.contains("-->")) inComment = false;
                continue;
            }
            if (trimmed.startsWith("<!--")) {
                if (!trimmed.contains("-->")) inComment = true;
                continue;
            }
            if (trimmed.isEmpty()) {
                nextTableBody = false;
                out.add(new WalkthroughLine(i, KIND_BODY, ""));
                continue;
            }
            if (isRuleLine(trimmed)) {
                nextTableBody = false;
                out.add(new WalkthroughLine(i, KIND_RULE, ""));
                continue;
            }
            int hashes = 0;
            while (hashes < trimmed.length() && hashes < 6 && trimmed.charAt(hashes) == '#') hashes++;
            if (hashes >= 1 && hashes < trimmed.length() && trimmed.charAt(hashes) == ' ') {
                nextTableBody = false;
                String title = stripInlineMarkdown(trimmed.substring(hashes + 1).trim());
                int kind = hashes == 1 ? KIND_H1 : (hashes == 2 ? KIND_H2 : KIND_H3);
                out.add(new WalkthroughLine(i, kind, title));
                if (hashes <= 2 && !title.isEmpty()) {
                    sections.add(new Heading(hashes, i, title));
                }
                continue;
            }
            if (trimmed.startsWith("|") && trimmed.endsWith("|") && trimmed.length() >= 3) {
                if (isTableSeparator(trimmed)) {
                    nextTableBody = true;
                    continue;
                }
                String formatted = formatTableRow(trimmed);
                int kind = nextTableBody ? KIND_TABLE_ROW : KIND_TABLE_HEAD;
                out.add(new WalkthroughLine(i, kind, formatted));
                continue;
            }
            nextTableBody = false;
            if (trimmed.startsWith("> ")) {
                out.add(new WalkthroughLine(i, KIND_QUOTE, stripInlineMarkdown(trimmed.substring(2).trim())));
            } else if (trimmed.startsWith("- ") || trimmed.startsWith("* ")) {
                out.add(new WalkthroughLine(i, KIND_BULLET, "\u2022 " + stripInlineMarkdown(trimmed.substring(2).trim())));
            } else {
                out.add(new WalkthroughLine(i, KIND_BODY, stripInlineMarkdown(trimmed)));
            }
        }
        return new WalkthroughParsed(true, out.toArray(new WalkthroughLine[0]), sections.toArray(new Heading[0]), raw.length);
    }

    private static boolean isRuleLine(String t) {
        if (t.length() < 3) return false;
        char c = t.charAt(0);
        if (c != '-' && c != '*' && c != '_') return false;
        for (int i = 0; i < t.length(); i++) {
            char ch = t.charAt(i);
            if (ch != c && ch != ' ') return false;
        }
        return true;
    }

    private static boolean isTableSeparator(String t) {
        for (int i = 0; i < t.length(); i++) {
            char ch = t.charAt(i);
            if (ch != '|' && ch != '-' && ch != ':' && ch != ' ') return false;
        }
        return t.indexOf('-') >= 0;
    }

    private static String formatTableRow(String t) {
        String inner = t.substring(1, t.length() - 1);
        String[] cells = inner.split("\\|", -1);
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < cells.length; i++) {
            if (i > 0) sb.append("  \u00b7  ");
            sb.append(stripInlineMarkdown(cells[i].trim()));
        }
        return sb.toString();
    }

    /** Strips inline Markdown emphasis/code/link markers (`**bold**`, `*em*`, `` `code` ``, `[label](url)`). */
    static String stripInlineMarkdown(String s) {
        if (s == null || s.isEmpty()) return "";
        StringBuilder out = new StringBuilder(s.length());
        int n = s.length();
        for (int i = 0; i < n; i++) {
            char c = s.charAt(i);
            if (c == '[') {
                int close = s.indexOf("](", i + 1);
                if (close > i) {
                    int end = s.indexOf(')', close + 2);
                    if (end > close) {
                        out.append(s, i + 1, close);
                        i = end;
                        continue;
                    }
                }
            }
            if (c == '*' || c == '`') {
                continue;
            }
            out.append(c);
        }
        return out.toString();
    }

    /** Returns the previous `#`/`##` heading source line strictly before `currentLine`, or -1 if none. */
    static int prevSectionLine(Heading[] sections, int currentLine) {
        if (sections == null) return -1;
        for (int i = sections.length - 1; i >= 0; i--) {
            if (sections[i].sourceLine < currentLine) return sections[i].sourceLine;
        }
        return -1;
    }

    /** Returns the next `#`/`##` heading source line strictly after `currentLine`, or -1 if none. */
    static int nextSectionLine(Heading[] sections, int currentLine) {
        if (sections == null) return -1;
        for (int i = 0; i < sections.length; i++) {
            if (sections[i].sourceLine > currentLine) return sections[i].sourceLine;
        }
        return -1;
    }

    // ---- Schema v2 Bookmark JSON roundtrip (matches Rust `guide_bookmark::TableState`)

    static final class Bookmark {
        int tab = NONE;
        int manualPage = 0;
        int manualZoomMilli = 1000;
        int manualPanXMilli = 500;
        int manualPanYMilli = 500;
        int mapIndex = 0;
        String activeMap = "";
        int mapZoomMilli = 1000;
        int mapPanXMilli = 500;
        int mapPanYMilli = 500;
        int guideLine = 0;
        int guideSubline = 0;
        String activeGuide = "";
    }

    /** Parses a Schema v2 `TableState` JSON string handed from Rust (`lowerBookmark`). Never throws. */
    static Bookmark parseBookmarkJson(String json) {
        Bookmark b = new Bookmark();
        if (!hasText(json)) return b;
        b.manualPage = Math.max(0, jsonInt(json, "manual_page", 0));
        b.mapIndex = Math.max(0, jsonInt(json, "map_index", 0));
        b.activeMap = jsonString(json, "active_map");
        b.guideLine = Math.max(0, jsonInt(json, "guide_line", 0));
        b.guideSubline = Math.max(0, jsonInt(json, "guide_subline", 0));
        b.activeGuide = jsonString(json, "active_guide");
        String tabName = jsonString(json, "active_tab");
        if ("manual".equals(tabName)) b.tab = MANUAL;
        else if ("map".equals(tabName)) b.tab = MAP;
        else if ("guide".equals(tabName) || "notes".equals(tabName)) b.tab = GUIDE;

        String mv = jsonObject(json, "manual_view");
        if (mv != null) {
            b.manualZoomMilli = clampMilliZoom(jsonInt(mv, "zoom_milli", 1000));
            b.manualPanXMilli = clampMilliPan(jsonInt(mv, "pan_x_milli", 500));
            b.manualPanYMilli = clampMilliPan(jsonInt(mv, "pan_y_milli", 500));
        }
        String mpv = jsonObject(json, "map_view");
        if (mpv != null) {
            b.mapZoomMilli = clampMilliZoom(jsonInt(mpv, "zoom_milli", 1000));
            b.mapPanXMilli = clampMilliPan(jsonInt(mpv, "pan_x_milli", 500));
            b.mapPanYMilli = clampMilliPan(jsonInt(mpv, "pan_y_milli", 500));
        }
        return b;
    }

    /** Encodes `b` into compact Schema v2 JSON accepted by `guide_bookmark::apply_bookmark_json`. */
    static String encodeBookmarkJson(Bookmark b) {
        if (b == null) return "{}";
        StringBuilder sb = new StringBuilder(256);
        sb.append("{\"version\":2");
        sb.append(",\"manual_page\":").append(Math.max(0, b.manualPage));
        sb.append(",\"manual_view\":{\"zoom_milli\":").append(clampMilliZoom(b.manualZoomMilli))
            .append(",\"pan_x_milli\":").append(clampMilliPan(b.manualPanXMilli))
            .append(",\"pan_y_milli\":").append(clampMilliPan(b.manualPanYMilli)).append('}');
        sb.append(",\"map_index\":").append(Math.max(0, b.mapIndex));
        if (hasText(b.activeMap)) {
            sb.append(",\"active_map\":\"").append(escapeJson(b.activeMap)).append('"');
        }
        sb.append(",\"map_view\":{\"zoom_milli\":").append(clampMilliZoom(b.mapZoomMilli))
            .append(",\"pan_x_milli\":").append(clampMilliPan(b.mapPanXMilli))
            .append(",\"pan_y_milli\":").append(clampMilliPan(b.mapPanYMilli)).append('}');
        sb.append(",\"guide_line\":").append(Math.max(0, b.guideLine));
        sb.append(",\"guide_subline\":").append(Math.max(0, b.guideSubline));
        if (hasText(b.activeGuide)) {
            sb.append(",\"active_guide\":\"").append(escapeJson(b.activeGuide)).append('"');
        }
        String tabStr = b.tab == MANUAL ? "manual" : (b.tab == MAP ? "map" : (b.tab == GUIDE ? "guide" : null));
        if (tabStr != null) {
            sb.append(",\"active_tab\":\"").append(tabStr).append('"');
        }
        sb.append('}');
        return sb.toString();
    }

    private static int clampMilliZoom(int z) { return z <= 0 ? 1000 : Math.max(1000, Math.min(4000, z)); }
    private static int clampMilliPan(int p) { return Math.max(0, Math.min(1000, p)); }

    private static String escapeJson(String s) {
        StringBuilder out = new StringBuilder(s.length() + 8);
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c == '"' || c == '\\') { out.append('\\').append(c); }
            else if (c == '\n') { out.append("\\n"); }
            else if (c == '\r') { out.append("\\r"); }
            else if (c == '\t') { out.append("\\t"); }
            else if (c >= 0x20) { out.append(c); }
        }
        return out.toString();
    }

    private static int findJsonKey(String json, String key) {
        String pat = "\"" + key + "\"";
        int idx = 0;
        int depth = 0;
        boolean inStr = false;
        while (idx < json.length()) {
            char c = json.charAt(idx);
            if (inStr) {
                if (c == '\\') { idx += 2; continue; }
                if (c == '"') inStr = false;
                idx++;
                continue;
            }
            if (c == '"') {
                if (depth == 1 && json.startsWith(pat, idx)) {
                    int after = idx + pat.length();
                    while (after < json.length() && Character.isWhitespace(json.charAt(after))) after++;
                    if (after < json.length() && json.charAt(after) == ':') {
                        after++;
                        while (after < json.length() && Character.isWhitespace(json.charAt(after))) after++;
                        return after;
                    }
                }
                inStr = true;
                idx++;
                continue;
            }
            if (c == '{') depth++;
            else if (c == '}') depth--;
            idx++;
        }
        return -1;
    }

    private static int jsonInt(String json, String key, int def) {
        int at = findJsonKey(json, key);
        if (at < 0 || at >= json.length()) return def;
        int end = at;
        if (json.charAt(end) == '-') end++;
        while (end < json.length() && Character.isDigit(json.charAt(end))) end++;
        if (end == at) return def;
        try { return Integer.parseInt(json.substring(at, end)); }
        catch (NumberFormatException e) { return def; }
    }

    private static String jsonString(String json, String key) {
        int at = findJsonKey(json, key);
        if (at < 0 || at >= json.length() || json.charAt(at) != '"') return "";
        StringBuilder sb = new StringBuilder();
        for (int i = at + 1; i < json.length(); i++) {
            char c = json.charAt(i);
            if (c == '\\' && i + 1 < json.length()) {
                char n = json.charAt(++i);
                if (n == 'n') sb.append('\n');
                else if (n == 'r') sb.append('\r');
                else if (n == 't') sb.append('\t');
                else sb.append(n);
            } else if (c == '"') {
                return sb.toString();
            } else {
                sb.append(c);
            }
        }
        return "";
    }

    private static String jsonObject(String json, String key) {
        int at = findJsonKey(json, key);
        if (at < 0 || at >= json.length() || json.charAt(at) != '{') return null;
        int depth = 0;
        boolean inStr = false;
        for (int i = at; i < json.length(); i++) {
            char c = json.charAt(i);
            if (inStr) {
                if (c == '\\') { i++; continue; }
                if (c == '"') inStr = false;
                continue;
            }
            if (c == '"') inStr = true;
            else if (c == '{') depth++;
            else if (c == '}') {
                depth--;
                if (depth == 0) return json.substring(at, i + 1);
            }
        }
        return null;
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
