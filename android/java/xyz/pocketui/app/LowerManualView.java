package xyz.pocketui.app;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.ColorMatrix;
import android.graphics.ColorMatrixColorFilter;
import android.graphics.Paint;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.StateListDrawable;
import android.graphics.pdf.PdfRenderer;
import android.os.Handler;
import android.os.Looper;
import android.os.ParcelFileDescriptor;
import android.text.Layout;
import android.text.SpannableStringBuilder;
import android.text.Spanned;
import android.text.style.ForegroundColorSpan;
import android.text.style.RelativeSizeSpan;
import android.text.style.StyleSpan;
import android.text.style.TypefaceSpan;
import android.util.DisplayMetrics;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.ScaleGestureDetector;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import java.io.File;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.RejectedExecutionException;

/** The lower screen's reading companion on a dual-screen handheld while a game runs above: the game's manual (a folder
 *  of page pictures as ScreenScraper's manual is kept, or a local PDF through Android's own PdfRenderer), a map, the printed box back, a Guide (controls, the player's own note, about
 *  the game) and the game's trophies, turned and zoomed by touch. The rules live in {@link LowerManualPager}.
 *
 *  With a desk picture ({@link #setDeskBitmap}) it is the whole second screen companion: the calm game desk on top
 *  with one tile for each thing to read below and Screen off (plain black until a tap). The reading tabs keep a slim
 *  bar: back to the desk, the tabs, page turning on the manual and Next to go round them all. Without one, Desk in
 *  the bar hands over to the caller's own desk (`onShowDesk`).
 *
 *  With a companion deck ({@link #setCompanionDeck}, our player's lower display) the desk's place is the deck the
 *  player paints (`src/companion_deck.rs`): the save slots, Fast forward, Screenshot, Mute, Pause menu, Screen off and
 *  the game's live achievements. Its taps go to the player; its tab for the game's reading opens the tabs here, and
 *  the achievements are the deck's own (the Trophies tab here stays away).
 *
 *  Nothing here ever takes the focus: the pad stays with the game on the other screen. PDF opening, page rendering and
 *  picture decoding run on one serial worker thread, never on the UI or GL thread; the PdfRenderer is touched only
 *  there, and {@link #close} closes it there too, after any render already running. Tab, page, zoom and scroll stay as
 *  they are for as long as the instance lives. */
final class LowerManualView extends FrameLayout {
    private static final String TAG = "PocketMvp";
    static final String EXTRA_MANUAL = "lowerManual";
    static final String EXTRA_BOX_BACK = "lowerBoxBack";
    static final String EXTRA_NOTE = "lowerNote";
    static final String EXTRA_TITLE = "lowerTitle";
    static final String EXTRA_BG = "lowerBg";
    static final String EXTRA_FG = "lowerFg";
    static final String EXTRA_ACCENT = "lowerAccent";
    static final String EXTRA_CONTROLS = "lowerControls";
    static final String EXTRA_INFO = "lowerInfo";
    static final String EXTRA_ACHIEVEMENTS = "lowerAchievements";
    static final String EXTRA_MAP = "lowerMap";
    static final String EXTRA_MAPS = "lowerMaps";
    static final String EXTRA_GUIDE_FILES = "lowerGuideFiles";
    static final String EXTRA_BOOKMARK = "lowerBookmark";
    static final String EXTRA_GAME_KEY = "lowerGameKey";

    /** Debounced Schema v2 bookmark sink wired to JNI (`PlayerSecond.nativeSaveGuideBookmark`). */
    interface BookmarkSink {
        void save(String json);
    }

    private static final int PDF_OPENING = 0, PDF_OPEN = 1, PDF_FAILED = 2;
    private static final int PAPER = Color.WHITE;

    private final String title, manualPath, noteText;
    private String controlsText, infoText, achievementsText;
    private final int bg, fg, accent;
    private final Runnable onShowDesk;
    /** The words shown (`lower_reading::LABELS` order, {@link #setLabels}); English until given. */
    private String[] wordsGiven = new String[0];
    /** The desk picture (owned by the caller, never recycled here) and what Screen off tells the caller. */
    private Bitmap deskPicture;
    private Runnable onScreenOff;
    private boolean startOnDesk, screenOff, paused;
    /** Size unit: density, held down on small panels (a 640x480 lower screen) so the bar still fits. */
    private final float u;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final ExecutorService worker = Executors.newSingleThreadExecutor(r -> {
        Thread t = new Thread(r, "lower-manual");
        t.setPriority(Thread.MIN_PRIORITY + 1); // below the game's threads
        t.setDaemon(true);
        return t;
    });

    // Worker thread only: the open PDF, or the page pictures of a manual folder.
    private ParcelFileDescriptor pdfFile;
    private PdfRenderer renderer;
    private String[] pageFiles;

    // Read on the worker to skip stale jobs; written on the UI thread.
    private volatile boolean closed;
    private volatile int currentPage;

    // UI thread only from here on.
    private final boolean manualLooksReadable;
    private int pdfState = PDF_OPENING;
    private int pageCount;
    private int tab;
    /** Bumped when the page area's size changes: renders for the old size are dropped. */
    private int generation;
    private final Set<Integer> pending = new HashSet<>();
    private final Set<Integer> brokenPages = new HashSet<>();
    private final LowerManualPager.PageCache<Bitmap> pages;
    private Bitmap zoomed;
    private int zoomedPage = -1;
    /** The page area size the cached pages were rendered for. */
    private int renderedW, renderedH;

    private final PageView manualView;
    private final Picture map, box;
    /** Multi-map paths (ScreenScraper map + Guides/ images + _shared/ charts) and 2-image LRU cache. */
    private String[] mapPaths = new String[0];
    private int mapIndex;
    private final LowerManualPager.PageCache<Bitmap> mapCache;
    /** Local `.txt` / `.md` walkthrough file paths read asynchronously on the `lower-manual` worker. */
    private String[] guideFilePaths = new String[0];
    private int guideFileIndex;
    private int guideLoadToken;
    private LowerManualPager.WalkthroughParsed guideParsed;
    private boolean guideLoading;
    private int guideCurrentLine;
    private TextView guideWalkthroughBody;
    private int[] guideCharOffsetByLine = new int[0];
    private int pendingRestoreGuideLine = -1;
    /** Persisted Schema v2 bookmark state & debounced JNI sink. */
    private LowerManualPager.Bookmark initialBookmark;
    private BookmarkSink bookmarkSink;
    private boolean bookmarkDirty;
    private boolean bookmarkRestored;
    private String lastBookmarkSent = "";
    private final Runnable bookmarkFlushTask = this::flushBookmarkNow;

    private final ScrollView guideScroll, trophiesScroll;
    private final LinearLayout guideColumn, trophiesColumn;
    private final TextView status, pageLabel, prev, next, zoomBadge, secPrev, secNext, desk, cycle;
    private final TextView[] chips = new TextView[LowerManualPager.TABS];
    private final TextView[] tiles = new TextView[LowerManualPager.TABS + 1];
    private final HorizontalScrollView chipScroll;
    /** The reading bar and the desk's tile row: their labels always fit. */
    private final FitRow bar, tileRow;
    /** Measures label widths the way the bold labels are drawn ({@link LowerManualPager.Measure}). */
    private final Paint labelPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final LowerManualPager.Measure measure = (words, size) -> {
        labelPaint.setTextSize(size);
        return labelPaint.measureText(words);
    };
    private final LinearLayout pageRow, column, deskPanel;
    private final DeskView deskView;
    /** The player's companion deck (null without one), its picture (owned here) and where it is shown. */
    private CompanionDeck companionDeck;
    private Bitmap companionPicture;
    /** The picture's generation (the player numbers them as it paints; a tap hands back the one drawn). */
    private long companionGen;
    private final CompanionView companionView;
    /** The first reading tab the deck was last told of, and the size it was told: told again when either changes. */
    private int companionReading = Integer.MIN_VALUE, companionW, companionH;
    /** No picture of the told size came yet: the deck is told again after this long (doubling up to the most), so a
     *  telling the player could not take (its GL context not ready yet) or a picture lost on the way never leaves the
     *  deck black without a place to tap. */
    private static final long COMPANION_RETRY_MS = 500, COMPANION_RETRY_MAX_MS = 4000;
    private long companionRetryMs = COMPANION_RETRY_MS;
    private final Runnable companionRetry = this::retryCompanion;

    /** The companion deck the player paints (`player_lower.rs`). Both are called on the UI thread. */
    interface CompanionDeck {
        /** The deck's place is `w` x `h` pixels, and the game's first reading tab is `reading` ({@link LowerManualPager}
         *  MANUAL, MAP, BOX or GUIDE; NONE without one). */
        void place(int w, int h, int reading);
        /** A finger lifted without a drag at (x, y), in the deck picture's own pixels, on the picture of `generation`
         *  (the one drawn on the panel then). */
        void tap(long generation, float x, float y);
    }
    private final View offCover;

    LowerManualView(
        Context context,
        String title,
        String manualPath,
        String boxBackPath,
        String noteText,
        int bgColor,
        int fgColor,
        int accentColor,
        Runnable onShowDesk
    ) {
        super(context);
        this.title = LowerManualPager.hasText(title) ? title.trim() : "";
        this.manualPath = manualPath;
        this.noteText = noteText;
        this.bg = bgColor | 0xff000000;
        this.fg = fgColor;
        this.accent = accentColor;
        this.onShowDesk = onShowDesk;
        DisplayMetrics m = context.getResources().getDisplayMetrics();
        this.u = LowerManualPager.unit(m.density, m.widthPixels, m.heightPixels);
        this.manualLooksReadable = LowerManualPager.isFolder(manualPath) || LowerManualPager.looksLikePdf(manualPath);
        this.pages = new LowerManualPager.PageCache<>(LowerManualPager.CACHE_PAGES, this::release);
        this.mapCache = new LowerManualPager.PageCache<>(LowerManualPager.MAP_CACHE_MAX, this::releaseMapBitmap);
        if (!manualLooksReadable) pdfState = PDF_FAILED;

        labelPaint.setTypeface(Typeface.create(Typeface.DEFAULT, Typeface.BOLD));
        setBackgroundColor(bg);
        column = new LinearLayout(context);
        column.setOrientation(LinearLayout.VERTICAL);
        addView(column, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT));

        FrameLayout body = new FrameLayout(context);
        column.addView(body, new LinearLayout.LayoutParams(LayoutParams.MATCH_PARENT, 0, 1f));
        int gap = px(10);
        manualView = new PageView(context, true, LowerManualPager.ZOOM);
        body.addView(manualView, frame(gap));
        map = new Picture(LowerManualPager.MAP, LowerManualPager.MAP_EDGE, LowerManualPager.MAP_PIXELS, "Loading the map");
        box = new Picture(LowerManualPager.BOX, LowerManualPager.BOX_EDGE, LowerManualPager.BOX_PIXELS, "Loading the box");
        box.setPath(boxBackPath);
        body.addView(map.view, frame(gap));
        body.addView(box.view, frame(gap));
        guideColumn = textColumn(context);
        guideScroll = scroller(context, guideColumn);
        guideScroll.setOnScrollChangeListener((v, scrollX, scrollY, oldX, oldY) -> onGuideScrolled(scrollY));
        body.addView(guideScroll, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT));
        trophiesColumn = textColumn(context);
        trophiesScroll = scroller(context, trophiesColumn);
        body.addView(trophiesScroll, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT));
        status = text(context, "", 16, alpha(fg, 0xb0), false);
        status.setGravity(Gravity.CENTER);
        status.setPadding(px(24), px(24), px(24), px(24));
        status.setLineSpacing(0f, 1.3f);
        body.addView(status, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT));

        View rule = new View(context);
        rule.setBackgroundColor(alpha(fg, 0x26));
        column.addView(rule, new LinearLayout.LayoutParams(LayoutParams.MATCH_PARENT, Math.max(1, Math.round(u))));

        pageRow = new LinearLayout(context);
        pageRow.setOrientation(LinearLayout.HORIZONTAL);
        pageRow.setGravity(Gravity.CENTER);
        pageRow.setPadding(px(10), px(6), px(10), 0);
        prev = button(context, "<", false);
        pageLabel = text(context, "", 14, alpha(fg, 0xd0), false);
        pageLabel.setGravity(Gravity.CENTER);
        pageLabel.setSingleLine(true);
        pageLabel.setEllipsize(android.text.TextUtils.TruncateAt.END);
        pageLabel.setMinWidth(px(100));
        next = button(context, ">", false);
        zoomBadge = button(context, "1.0x", true);
        zoomBadge.setVisibility(GONE);
        zoomBadge.setOnClickListener(v -> resetActiveZoom());
        secPrev = button(context, "< Sec", false);
        secPrev.setVisibility(GONE);
        secPrev.setOnClickListener(v -> jumpGuideSection(-1));
        secNext = button(context, "Sec >", false);
        secNext.setVisibility(GONE);
        secNext.setOnClickListener(v -> jumpGuideSection(1));
        pageRow.addView(prev, wrap(0));
        LinearLayout.LayoutParams labelAt = new LinearLayout.LayoutParams(0, LayoutParams.WRAP_CONTENT, 1f);
        labelAt.leftMargin = px(8);
        labelAt.rightMargin = px(8);
        pageRow.addView(pageLabel, labelAt);
        pageRow.addView(next, wrap(0));
        pageRow.addView(secPrev, wrap(px(8)));
        pageRow.addView(secNext, wrap(px(4)));
        pageRow.addView(zoomBadge, wrap(px(8)));
        column.addView(pageRow, new LinearLayout.LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT));
        prev.setOnClickListener(v -> stepRow(-1));
        next.setOnClickListener(v -> stepRow(1));

        bar = new FitRow(context, false);
        bar.setOrientation(LinearLayout.HORIZONTAL);
        bar.setGravity(Gravity.CENTER_VERTICAL);
        bar.setPadding(px(LowerManualPager.BAR_SIDE), px(8), px(LowerManualPager.BAR_SIDE), px(10));
        chipScroll = new HorizontalScrollView(context);
        chipScroll.setHorizontalScrollBarEnabled(false);
        chipScroll.setFillViewport(false);
        LinearLayout chipRow = new LinearLayout(context);
        chipRow.setOrientation(LinearLayout.HORIZONTAL);
        chipScroll.addView(chipRow, new LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT));
        desk = button(context, "\u2190 Desk", false);
        desk.setOnClickListener(v -> showDesk());
        bar.addView(desk, wrap(0));
        for (int t = 0; t < LowerManualPager.TABS; t++) {
            final int which = t;
            chips[t] = button(context, LowerManualPager.TAB_NAMES[t], true);
            chips[t].setOnClickListener(v -> show(which));
            chipRow.addView(chips[t], wrap(t == 0 ? 0 : px(LowerManualPager.TAB_GAP)));
        }
        LinearLayout.LayoutParams chipsAt = new LinearLayout.LayoutParams(0, LayoutParams.WRAP_CONTENT, 1f);
        chipsAt.leftMargin = px(LowerManualPager.BAR_GAP);
        bar.addView(chipScroll, chipsAt);
        cycle = button(context, "Next \u25b8", false);
        cycle.setTextColor(bg);
        cycle.setTypeface(Typeface.create(Typeface.DEFAULT, Typeface.BOLD));
        cycle.setBackground(chipBackground(true));
        cycle.setOnClickListener(v -> switchOn());
        bar.addView(cycle, wrap(px(LowerManualPager.BAR_GAP)));
        column.addView(bar, new LinearLayout.LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT));

        deskPanel = new LinearLayout(context);
        deskPanel.setOrientation(LinearLayout.VERTICAL);
        deskPanel.setVisibility(GONE);
        addView(deskPanel, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT));
        deskView = new DeskView(context);
        deskPanel.addView(deskView, new LinearLayout.LayoutParams(LayoutParams.MATCH_PARENT, 0, LowerManualPager.DESK_PICTURE));
        tileRow = new FitRow(context, true);
        tileRow.setOrientation(LinearLayout.HORIZONTAL);
        tileRow.setGravity(Gravity.CENTER_HORIZONTAL);
        tileRow.setPadding(px(LowerManualPager.TILE_ROW_SIDE), px(LowerManualPager.TILE_ROW_TOP),
            px(LowerManualPager.TILE_ROW_SIDE), px(LowerManualPager.TILE_ROW_BOTTOM));
        deskPanel.addView(tileRow, new LinearLayout.LayoutParams(LayoutParams.MATCH_PARENT, 0, 1f - LowerManualPager.DESK_PICTURE));
        for (int t = 0; t <= LowerManualPager.TABS; t++) {
            final boolean off = t == LowerManualPager.TABS;
            final int which = t;
            tiles[t] = tile(context, off ? "Screen off" : LowerManualPager.TAB_NAMES[t], off);
            tiles[t].setOnClickListener(v -> { if (paused) return; if (off) screenOff(); else show(which); });
            LinearLayout.LayoutParams at = new LinearLayout.LayoutParams(0, LayoutParams.MATCH_PARENT, 1f);
            at.leftMargin = px(LowerManualPager.TILE_MARGIN);
            at.rightMargin = px(LowerManualPager.TILE_MARGIN);
            tileRow.addView(tiles[t], at);
        }

        companionView = new CompanionView(context);
        companionView.setVisibility(GONE);
        addView(companionView, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT));

        offCover = new View(context);
        offCover.setBackgroundColor(Color.BLACK);
        offCover.setVisibility(GONE);
        offCover.setClickable(true);
        offCover.setOnClickListener(v -> wake());
        addView(offCover, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT));

        rebuildGuide();
        rebuildTrophies();
        tab = LowerManualPager.settle(LowerManualPager.MANUAL, has());
        noFocus(this);
        apply();
        if (manualLooksReadable) submit(this::openManual);
    }

    /** Optional extras beside the launch's: the console's controls in short (mappings split by middle dots, U+00B7) and a cached
     *  description of the game. Both go to the Guide tab (Controls, then the Note, then About). */
    void setGameExtras(String controlsText, String infoText) {
        if (closed) return;
        this.controlsText = controlsText;
        this.infoText = infoText;
        rebuildGuide();
        refresh();
    }

    /** Optional: the game's trophies as text, shown in a Trophies tab when not empty. */
    void setAchievementsText(String achievementsText) {
        if (closed) return;
        this.achievementsText = achievementsText;
        rebuildTrophies();
        refresh();
    }

    /** Optional: a single map picture of the game's world (delegates to {@link #setMapPaths}). */
    void setMapPath(String mapPath) {
        if (closed) return;
        if (mapPaths.length > 0) return;
        setMapPaths(LowerManualPager.splitPaths("", mapPath));
    }

    /** Optional: ordered list of maps and `_shared/` reference charts (by file path, zero Binder bloat). */
    void setMapPaths(String[] paths) {
        if (closed) return;
        mapPaths = paths == null ? new String[0] : paths.clone();
        mapIndex = LowerManualPager.clampPage(mapIndex, mapPaths.length);
        if (initialBookmark != null) {
            restoreMapSelectionFromBookmark(initialBookmark);
        }
        applyActiveMapPath(false);
        refresh();
    }

    /** Optional: ordered list of `.txt`/`.md` walkthrough file paths loaded asynchronously on the worker thread. */
    void setGuideFiles(String[] paths) {
        if (closed) return;
        guideFilePaths = paths == null ? new String[0] : paths.clone();
        guideFileIndex = LowerManualPager.clampPage(guideFileIndex, guideFilePaths.length);
        if (initialBookmark != null) {
            restoreGuideSelectionFromBookmark(initialBookmark);
        }
        guideParsed = null;
        guideLoading = false;
        if (guideFilePaths.length > 0) {
            requestActiveGuideFile();
        } else {
            rebuildGuide();
        }
        refresh();
    }

    /** Optional: initial Schema v2 bookmark JSON (`lowerBookmark`) and async JNI save sink (`nativeSaveGuideBookmark`). */
    void setBookmark(String initialJson, BookmarkSink sink) {
        if (closed) return;
        bookmarkSink = sink;
        if (!LowerManualPager.hasText(initialJson)) return;
        LowerManualPager.Bookmark b = LowerManualPager.parseBookmarkJson(initialJson);
        initialBookmark = b;
        currentPage = Math.max(0, b.manualPage);
        manualView.setPendingViewport(b.manualZoomMilli, b.manualPanXMilli, b.manualPanYMilli);
        restoreMapSelectionFromBookmark(b);
        map.view.setPendingViewport(b.mapZoomMilli, b.mapPanXMilli, b.mapPanYMilli);
        restoreGuideSelectionFromBookmark(b);
        guideCurrentLine = Math.max(0, b.guideLine);
        pendingRestoreGuideLine = guideCurrentLine;
        applyActiveMapPath(true);
        if (guideFilePaths.length > 0) {
            requestActiveGuideFile();
        }
        if (!startOnDesk && b.tab != LowerManualPager.NONE && !bookmarkRestored) {
            bookmarkRestored = true;
            show(b.tab);
        } else {
            refresh();
        }
    }

    private void restoreMapSelectionFromBookmark(LowerManualPager.Bookmark b) {
        if (mapPaths.length == 0) { mapIndex = 0; return; }
        if (LowerManualPager.hasText(b.activeMap)) {
            for (int i = 0; i < mapPaths.length; i++) {
                if (new File(mapPaths[i]).getName().equals(b.activeMap)) {
                    mapIndex = i;
                    return;
                }
            }
        }
        mapIndex = LowerManualPager.clampPage(b.mapIndex, mapPaths.length);
    }

    private void restoreGuideSelectionFromBookmark(LowerManualPager.Bookmark b) {
        if (guideFilePaths.length == 0) { guideFileIndex = 0; return; }
        if (LowerManualPager.hasText(b.activeGuide)) {
            for (int i = 0; i < guideFilePaths.length; i++) {
                if (new File(guideFilePaths[i]).getName().equals(b.activeGuide)) {
                    guideFileIndex = i;
                    return;
                }
            }
        }
        guideFileIndex = LowerManualPager.clampPage(guideFileIndex, guideFilePaths.length);
    }

    private void applyActiveMapPath(boolean keepPendingViewport) {
        if (mapPaths.length == 0) {
            map.setPath(null);
            return;
        }
        String path = mapPaths[LowerManualPager.clampPage(mapIndex, mapPaths.length)];
        Bitmap cached = mapCache.get(mapIndex);
        if (cached != null && !cached.isRecycled()) {
            map.setCached(path, cached, keepPendingViewport);
        } else {
            map.setPath(path);
        }
    }

    /** Optional: the words shown in the interface's language, in `lower_reading::LABELS` order (Manual, Map, Box, Guide,
     *  Achievements, Screen off, Back, Notes, Controls, About the game, Walkthrough, Prev section, Next section);
     *  a missing or blank one stays English. */
    void setLabels(String[] labels) {
        if (closed) return;
        wordsGiven = labels == null ? new String[0] : labels.clone();
        desk.setText("\u2190 " + LowerManualPager.word(wordsGiven, LowerManualPager.W_BACK, "Desk"));
        for (int t = 0; t < LowerManualPager.TABS; t++) {
            String name = tabName(t);
            chips[t].setText(name);
            tiles[t].setText(name);
        }
        tiles[LowerManualPager.TABS].setText(LowerManualPager.word(wordsGiven, LowerManualPager.W_SCREEN_OFF, "Screen off"));
        secPrev.setText("< " + LowerManualPager.word(wordsGiven, LowerManualPager.W_PREV_SEC, "Sec"));
        secNext.setText(LowerManualPager.word(wordsGiven, LowerManualPager.W_NEXT_SEC, "Sec") + " >");
        // New words: fitted again (a tile of fixed width may not ask for a new layout by itself).
        bar.requestLayout();
        tileRow.requestLayout();
        rebuildGuide();
        rebuildTrophies();
        refresh();
    }

    private String tabName(int tab) {
        return LowerManualPager.word(wordsGiven, LowerManualPager.TAB_WORDS[tab], LowerManualPager.TAB_NAMES[tab]);
    }

    /** Optional: the calm game desk (the console with the game in it) as the companion's home, and what Screen off
     *  should tell the caller (null: the view only goes black). The bitmap stays the caller's; null removes the desk. */
    void setDeskBitmap(Bitmap desk, Runnable onScreenOff) {
        if (closed) return;
        this.deskPicture = desk != null && !desk.isRecycled() ? desk : null;
        this.onScreenOff = onScreenOff;
        deskView.invalidate();
        if (deskPicture != null && startOnDesk && !screenOff) tab = LowerManualPager.DESK;
        if (deskPicture == null) screenOff = false;
        refresh();
    }

    /** Start on the desk (Console desk) rather than the first thing to read (Manual & notes). Applies once a desk
     *  picture is there. */
    void startOnDesk(boolean desk) {
        if (closed) return;
        startOnDesk = desk;
        show(desk ? LowerManualPager.DESK : LowerManualPager.MANUAL);
    }

    /** True if at least one of manual PDF (readable, >= 1 page), box-back image, or non-empty note text is available.
     *  Also true for a readable map, controls or info text, or trophies. The desk picture alone is not content. A PDF
     *  that looks right counts until opening it on the worker proves otherwise; the view then moves on by itself. */
    boolean hasContent() {
        return LowerManualPager.count(has()) > 0;
    }

    /** Pauses or unpauses the companion deck when the upper pause menu opens/closes: Console desk dims gently and locks
     *  taps while Screen off stays pure black; Manual & notes reading tabs remain bright and calmly readable. */
    void setPaused(boolean paused) {
        if (closed || this.paused == paused) return;
        this.paused = paused;
        if (paused) flushBookmarkNow();
        companionView.invalidate();
        deskView.invalidate();
    }

    /** Switches cleanly when the view becomes visible again after pause (keeps exact page & zoom/tab state!). */
    void onShown() {
        if (closed) return;
        noFocus(this);
        refresh();
        manualView.invalidate();
        map.view.invalidate();
        box.view.invalidate();
    }

    /** Releases PdfRenderer, ParcelFileDescriptor, background thread and cached Bitmaps cleanly. */
    void close() {
        if (closed) return;
        flushBookmarkNow();
        closed = true;
        main.removeCallbacksAndMessages(null);
        try {
            worker.execute(this::closePdf);
        } catch (RejectedExecutionException gone) {
            // Already shut down: nothing left to close there.
        }
        worker.shutdown();
        manualView.setPicture(null, 0, 0, false);
        pages.clear();
        recycle(zoomed);
        zoomed = null;
        map.drop();
        mapCache.clear();
        box.drop();
        pending.clear();
        companionDeck = null;
        recycle(companionPicture);
        companionPicture = null;
    }

    // ---- tabs

    private boolean[] has() {
        boolean[] has = new boolean[LowerManualPager.TABS];
        has[LowerManualPager.MANUAL] = manualLooksReadable && pdfState != PDF_FAILED;
        has[LowerManualPager.MAP] = map.available() || mapPaths.length > 0;
        has[LowerManualPager.BOX] = box.available();
        has[LowerManualPager.GUIDE] = !LowerManualPager.guideSections(controlsText, noteText, infoText).isEmpty()
            || guideFilePaths.length > 0;
        // With the companion deck, the achievements are its own page (live from the player's session).
        has[LowerManualPager.TROPHIES] = companionDeck == null && LowerManualPager.hasText(achievementsText);
        return has;
    }

    private boolean hasDesk() { return companionDeck != null || (deskPicture != null && !deskPicture.isRecycled()); }

    /** Makes the player's companion deck the desk's place (null: back to the desk picture and its tiles). */
    void setCompanionDeck(CompanionDeck deck) {
        if (closed) return;
        companionDeck = deck;
        companionReading = Integer.MIN_VALUE;
        if (deck == null) {
            setCompanionPicture(null, 0);
            main.removeCallbacks(companionRetry);
        }
        refresh();
    }

    /** The deck's newest picture and its generation (it becomes this view's; null: none). UI thread. */
    void setCompanionPicture(Bitmap picture, long generation) {
        Bitmap old = companionPicture;
        companionPicture = closed ? null : picture;
        companionGen = closed ? 0 : generation;
        if (closed) recycle(picture);
        if (old != null && old != companionPicture) recycle(old);
        if (companionPicture != null && companionPicture.getWidth() == companionW && companionPicture.getHeight() == companionH) {
            main.removeCallbacks(companionRetry);
            companionRetryMs = COMPANION_RETRY_MS;
        }
        companionView.invalidate();
    }

    /** No picture of the told size came: tell the deck again (it paints anew), and wait a little longer next time. */
    private void retryCompanion() {
        if (closed || companionDeck == null) return;
        Bitmap b = companionPicture;
        if (b != null && b.getWidth() == companionW && b.getHeight() == companionH) return;
        android.util.Log.i(TAG, "lower manual: no companion picture yet, telling the deck again");
        companionRetryMs = Math.min(companionRetryMs * 2, COMPANION_RETRY_MAX_MS);
        companionReading = Integer.MIN_VALUE;
        tellCompanion();
    }

    /** What the deck asked this view to do after a tap: 2 the game's reading, 3 Screen off. UI thread. */
    void companionAnswer(int answer) {
        if (closed) return;
        if (answer == 2) show(LowerManualPager.MANUAL);
        else if (answer == 3) screenOff();
    }

    /** Tells the deck its size and the game's first reading tab when either changed. */
    private void tellCompanion() {
        CompanionDeck deck = companionDeck;
        int w = companionView.getWidth(), h = companionView.getHeight();
        if (deck == null || w <= 0 || h <= 0) return;
        int reading = LowerManualPager.settle(LowerManualPager.MANUAL, has());
        if (reading == companionReading && w == companionW && h == companionH) return;
        companionReading = reading;
        companionW = w;
        companionH = h;
        try {
            deck.place(w, h, reading);
        } catch (RuntimeException failed) {
            android.util.Log.w(TAG, "lower manual: companion deck not told: " + failed);
        }
        // Until its picture of this size is here (setCompanionPicture), the deck is told again now and then.
        main.removeCallbacks(companionRetry);
        Bitmap b = companionPicture;
        if (b == null || b.getWidth() != w || b.getHeight() != h) main.postDelayed(companionRetry, companionRetryMs);
    }

    private void show(int wanted) {
        if (closed) return;
        int prevTab = tab;
        int to = LowerManualPager.settle(wanted, has());
        // The desk is a place of its own, and where an empty companion goes.
        if (hasDesk() && (wanted == LowerManualPager.DESK || to == LowerManualPager.NONE)) to = LowerManualPager.DESK;
        tab = to;
        apply();
        if (tab != prevTab && tab >= 0 && tab < LowerManualPager.TABS) {
            markBookmarkDirty(true);
        }
    }

    private void refresh() { show(tab); }

    private void switchOn() {
        if (closed) return;
        boolean[] has = has();
        int to = LowerManualPager.cycle(tab, has);
        if (to == LowerManualPager.DESK && hasDesk()) {
            show(LowerManualPager.DESK);
        } else if (to == LowerManualPager.DESK) {
            // The round ends at the caller's desk; the next Next starts it again from the first tab.
            tab = LowerManualPager.settle(LowerManualPager.NONE, has);
            apply();
            showDesk();
        } else {
            tab = to;
            apply();
        }
    }

    private void showDesk() {
        if (closed) return;
        if (hasDesk()) { show(LowerManualPager.DESK); return; }
        if (onShowDesk == null) return;
        try {
            onShowDesk.run();
        } catch (RuntimeException failed) {
            android.util.Log.w(TAG, "lower manual: desk switch failed: " + failed);
        }
    }

    /** Screen off: plain black (nothing lit on an OLED panel) until a tap anywhere brings the desk back. */
    private void screenOff() {
        if (closed) return;
        screenOff = true;
        apply();
        if (onScreenOff != null) {
            try {
                onScreenOff.run();
            } catch (RuntimeException failed) {
                android.util.Log.w(TAG, "lower manual: screen off failed: " + failed);
            }
        }
    }

    private void wake() {
        if (closed || !screenOff || paused) return;
        screenOff = false;
        show(LowerManualPager.DESK);
    }

    /** Shows the current tab and brings the bar in line with it. */
    private void apply() {
        boolean[] has = has();
        offCover.setVisibility(screenOff ? VISIBLE : GONE);
        boolean onDesk = tab == LowerManualPager.DESK && hasDesk();
        boolean deck = companionDeck != null;
        deskPanel.setVisibility(onDesk && !deck && !screenOff ? VISIBLE : GONE);
        companionView.setVisibility(onDesk && deck && !screenOff ? VISIBLE : GONE);
        tellCompanion();
        column.setVisibility(onDesk || screenOff ? GONE : VISIBLE);
        for (int t = 0; t < LowerManualPager.TABS; t++) tiles[t].setVisibility(has[t] ? VISIBLE : GONE);
        desk.setVisibility(hasDesk() || onShowDesk != null ? VISIBLE : GONE);
        if (onDesk) deskView.invalidate();
        for (int t = 0; t < LowerManualPager.TABS; t++) {
            chips[t].setVisibility(has[t] ? VISIBLE : GONE);
            boolean on = t == tab;
            chips[t].setSelected(on);
            chips[t].setTextColor(on ? bg : alpha(fg, 0xd8));
            chips[t].setTypeface(Typeface.create(Typeface.DEFAULT, on ? Typeface.BOLD : Typeface.NORMAL));
        }
        cycle.setVisibility(LowerManualPager.count(has) > 0 ? VISIBLE : GONE);
        manualView.setVisibility(tab == LowerManualPager.MANUAL ? VISIBLE : INVISIBLE);
        map.view.setVisibility(tab == LowerManualPager.MAP ? VISIBLE : INVISIBLE);
        box.view.setVisibility(tab == LowerManualPager.BOX ? VISIBLE : INVISIBLE);
        guideScroll.setVisibility(tab == LowerManualPager.GUIDE ? VISIBLE : GONE);
        trophiesScroll.setVisibility(tab == LowerManualPager.TROPHIES ? VISIBLE : GONE);
        if (tab == LowerManualPager.MANUAL) {
            ensurePages();
        } else if (tab == LowerManualPager.MAP) {
            map.load();
        } else if (tab == LowerManualPager.BOX) {
            box.load();
        }
        updateStatus();
        updatePageRow();
    }

    private void updateStatus() {
        String message = "";
        if (tab == LowerManualPager.NONE) {
            message = (title.isEmpty() ? "" : title + "\n\n") + "Nothing to read for this game yet."
                + (onShowDesk != null ? "\nTap Desk for the game desk." : "");
        } else if (tab == LowerManualPager.MANUAL) {
            if (pdfState == PDF_OPENING) message = "Opening the manual";
            else if (brokenPages.contains(currentPage)) message = "This page could not be shown.";
            else if (!manualView.hasPicture()) message = "Loading page " + (currentPage + 1);
        } else if (tab == LowerManualPager.MAP && !map.view.hasPicture()) {
            message = map.waiting;
        } else if (tab == LowerManualPager.BOX && !box.view.hasPicture()) {
            message = box.waiting;
        }
        status.setText(message);
        status.setVisibility(message.isEmpty() ? GONE : VISIBLE);
    }

    private void updatePageRow() {
        boolean showPrevNext = false;
        boolean showSec = false;
        boolean showZoom = false;
        String labelText = "";
        boolean canPrev = false, canNext = false;
        float activeZoom = 1f;

        if (tab == LowerManualPager.MANUAL) {
            boolean multi = pdfState == PDF_OPEN && pageCount > 1;
            activeZoom = manualView.currentZoom();
            showZoom = manualView.isZoomed();
            if (multi) {
                showPrevNext = true;
                labelText = LowerManualPager.pageLabel(currentPage, pageCount);
                canPrev = currentPage > 0;
                canNext = currentPage < pageCount - 1;
            }
        } else if (tab == LowerManualPager.MAP) {
            boolean multi = mapPaths.length > 1;
            activeZoom = map.view.currentZoom();
            showZoom = map.view.isZoomed();
            if (multi) {
                showPrevNext = true;
                labelText = LowerManualPager.itemLabel(mapIndex, mapPaths);
                canPrev = true;
                canNext = true;
            } else if (mapPaths.length == 1 && showZoom) {
                labelText = LowerManualPager.fileLabel(mapPaths[0]);
            }
        } else if (tab == LowerManualPager.GUIDE) {
            boolean multi = guideFilePaths.length > 1;
            boolean hasSections = guideParsed != null && guideParsed.sections.length > 0;
            if (multi) {
                showPrevNext = true;
                labelText = LowerManualPager.itemLabel(guideFileIndex, guideFilePaths);
                canPrev = true;
                canNext = true;
            } else if (guideFilePaths.length == 1 && hasSections) {
                labelText = LowerManualPager.fileLabel(guideFilePaths[0]);
            }
            showSec = hasSections;
        }

        boolean visible = showPrevNext || showSec || showZoom;
        pageRow.setVisibility(visible ? VISIBLE : GONE);
        if (!visible) return;

        prev.setVisibility(showPrevNext ? VISIBLE : GONE);
        next.setVisibility(showPrevNext ? VISIBLE : GONE);
        prev.setAlpha(canPrev ? 1f : 0.35f);
        next.setAlpha(canNext ? 1f : 0.35f);
        pageLabel.setText(labelText);
        pageLabel.setVisibility(labelText.isEmpty() ? GONE : VISIBLE);
        secPrev.setVisibility(showSec ? VISIBLE : GONE);
        secNext.setVisibility(showSec ? VISIBLE : GONE);
        if (showSec && guideParsed != null) {
            secPrev.setAlpha(LowerManualPager.prevSectionLine(guideParsed.sections, guideCurrentLine) >= 0 ? 1f : 0.35f);
            secNext.setAlpha(LowerManualPager.nextSectionLine(guideParsed.sections, guideCurrentLine) >= 0 ? 1f : 0.35f);
        }
        zoomBadge.setVisibility(showZoom ? VISIBLE : GONE);
        if (showZoom) {
            zoomBadge.setText(LowerManualPager.zoomLabel(activeZoom));
        }
    }

    private void stepRow(int delta) {
        if (closed) return;
        if (tab == LowerManualPager.MANUAL) {
            turn(delta);
        } else if (tab == LowerManualPager.MAP) {
            turnMap(delta);
        } else if (tab == LowerManualPager.GUIDE) {
            turnGuideFile(delta);
        }
    }

    private void resetActiveZoom() {
        if (closed) return;
        if (tab == LowerManualPager.MANUAL && manualView.isZoomed()) {
            manualView.resetZoom();
            zoomChanged(manualView, false);
            markBookmarkDirty(true);
        } else if (tab == LowerManualPager.MAP && map.view.isZoomed()) {
            map.view.resetZoom();
            updatePageRow();
            markBookmarkDirty(true);
        } else if (tab == LowerManualPager.BOX && box.view.isZoomed()) {
            box.view.resetZoom();
        }
    }

    private void turnMap(int delta) {
        if (closed || mapPaths.length <= 1) return;
        int n = mapPaths.length;
        int to = (mapIndex + delta % n + n) % n;
        if (to == mapIndex) return;
        mapIndex = to;
        map.view.clearPendingViewport();
        map.view.resetZoom();
        applyActiveMapPath(false);
        map.load();
        updateStatus();
        updatePageRow();
        markBookmarkDirty(true);
    }

    private void turnGuideFile(int delta) {
        if (closed || guideFilePaths.length <= 1) return;
        int n = guideFilePaths.length;
        int to = (guideFileIndex + delta % n + n) % n;
        if (to == guideFileIndex) return;
        guideFileIndex = to;
        guideCurrentLine = 0;
        pendingRestoreGuideLine = 0;
        requestActiveGuideFile();
        markBookmarkDirty(true);
    }

    private void jumpGuideSection(int dir) {
        if (closed || guideParsed == null || guideParsed.sections.length == 0) return;
        int targetLine = dir < 0
            ? LowerManualPager.prevSectionLine(guideParsed.sections, guideCurrentLine)
            : LowerManualPager.nextSectionLine(guideParsed.sections, guideCurrentLine);
        if (targetLine < 0) return;
        guideCurrentLine = targetLine;
        scrollGuideToSourceLine(targetLine);
        updatePageRow();
        markBookmarkDirty(true);
    }

    // ---- the manual

    private void turn(int delta) {
        if (closed || tab != LowerManualPager.MANUAL || pdfState != PDF_OPEN) return;
        int to = LowerManualPager.clampPage(currentPage + delta, pageCount);
        if (to == currentPage) return;
        currentPage = to;
        dropZoomed();
        manualView.clearPendingViewport();
        manualView.resetZoom();
        // The new page or, until it is rendered, "Loading page N": never the old page under the new number.
        manualView.setPicture(pages.get(to), 0, 0, false);
        ensurePages();
        updateStatus();
        updatePageRow();
        markBookmarkDirty(true);
    }

    /** Asks for the page shown and its neighbours at 1x, and for the zoomed render when the glass is on. */
    private void ensurePages() {
        if (closed || pdfState != PDF_OPEN || manualView.getWidth() <= 0 || manualView.getHeight() <= 0) return;
        int[] keep = LowerManualPager.keepPages(currentPage, pageCount);
        pages.retain(keep);
        for (int page : keep) {
            if (!pages.has(page) && !brokenPages.contains(page)) request(page, false);
        }
        if (manualView.isZoomed() && zoomedPage != currentPage) request(currentPage, true);
    }

    private void request(int page, boolean zoom) {
        int key = page * 2 + (zoom ? 1 : 0);
        if (!pending.add(key)) return;
        final int w = manualView.getWidth(), h = manualView.getHeight(), gen = generation;
        submit(() -> renderPage(page, zoom, w, h, gen));
    }

    /** Worker thread: the folder's page pictures, else the PDF. */
    private void openManual() {
        if (closed) return;
        int count = 0;
        if (LowerManualPager.isFolder(manualPath)) {
            pageFiles = LowerManualPager.pagePictures(manualPath);
            count = pageFiles.length;
            if (count < 1) pageFiles = null;
        } else {
            try {
                pdfFile = ParcelFileDescriptor.open(new File(manualPath), ParcelFileDescriptor.MODE_READ_ONLY);
                renderer = new PdfRenderer(pdfFile);
                count = renderer.getPageCount();
            } catch (java.io.IOException | RuntimeException failed) {
                android.util.Log.w(TAG, "lower manual: cannot open the manual: " + failed);
                count = 0;
            }
        }
        if (count < 1) closePdf();
        final int pages = count;
        main.post(() -> {
            if (closed) return;
            pdfState = pages > 0 ? PDF_OPEN : PDF_FAILED;
            pageCount = pages;
            currentPage = LowerManualPager.clampPage(currentPage, pages);
            refresh();
        });
    }

    /** Worker thread: one page as a bitmap on white paper, handed to the UI thread. */
    private void renderPage(int page, boolean zoom, int viewW, int viewH, int gen) {
        int now = currentPage;
        if (closed || (renderer == null && pageFiles == null) || (zoom ? page != now : Math.abs(page - now) > 1)) {
            main.post(() -> pending.remove(page * 2 + (zoom ? 1 : 0)));
            return;
        }
        Bitmap bitmap = null;
        boolean broken = false;
        PdfRenderer.Page open = null;
        try {
            if (pageFiles != null) {
                bitmap = pagePicture(pageFiles[page], viewW, viewH, zoom);
                broken = bitmap == null && !zoom;
            } else {
                open = renderer.openPage(page);
                int[] size = LowerManualPager.renderSize(open.getWidth(), open.getHeight(), viewW, viewH, zoom ? LowerManualPager.ZOOM : 1f);
                bitmap = Bitmap.createBitmap(size[0], size[1], Bitmap.Config.ARGB_8888);
                bitmap.eraseColor(PAPER);
                open.render(bitmap, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY);
            }
        } catch (RuntimeException | OutOfMemoryError failed) {
            android.util.Log.w(TAG, "lower manual: page " + (page + 1) + " not rendered: " + failed);
            if (bitmap != null) bitmap.recycle();
            bitmap = null;
            broken = !zoom && !(failed instanceof OutOfMemoryError);
        } finally {
            if (open != null) {
                try { open.close(); } catch (RuntimeException ignored) { /* already closed */ }
            }
        }
        final Bitmap done = bitmap;
        final boolean bad = broken;
        main.post(() -> delivered(page, zoom, gen, done, bad));
    }

    /** Worker thread: a page picture decoded no larger than needed and drawn at its render size on white paper; null
     *  when it can't be read. */
    private static Bitmap pagePicture(String file, int viewW, int viewH, boolean zoom) {
        BitmapFactory.Options bounds = new BitmapFactory.Options();
        bounds.inJustDecodeBounds = true;
        BitmapFactory.decodeFile(file, bounds);
        if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null;
        int[] size = LowerManualPager.renderSize(bounds.outWidth, bounds.outHeight, viewW, viewH, zoom ? LowerManualPager.ZOOM : 1f);
        BitmapFactory.Options options = new BitmapFactory.Options();
        options.inSampleSize = LowerManualPager.pageSample(bounds.outWidth, bounds.outHeight, size);
        options.inPreferredConfig = Bitmap.Config.ARGB_8888;
        Bitmap read = BitmapFactory.decodeFile(file, options);
        if (read == null) return null;
        try {
            Bitmap out = Bitmap.createBitmap(size[0], size[1], Bitmap.Config.ARGB_8888);
            out.eraseColor(PAPER);
            new Canvas(out).drawBitmap(read, null, new RectF(0, 0, size[0], size[1]), new Paint(Paint.FILTER_BITMAP_FLAG | Paint.ANTI_ALIAS_FLAG));
            return out;
        } finally {
            read.recycle();
        }
    }

    private void delivered(int page, boolean zoom, int gen, Bitmap bitmap, boolean broken) {
        pending.remove(page * 2 + (zoom ? 1 : 0));
        if (closed || gen != generation) {
            recycle(bitmap);
            if (!closed) ensurePages();
            return;
        }
        if (broken) {
            brokenPages.add(page);
            if (page == currentPage) manualView.setPicture(null, 0, 0, false);
        }
        if (bitmap == null) { updateStatus(); return; }
        if (zoom) {
            if (page != currentPage || !manualView.isZoomed()) { recycle(bitmap); return; }
            Bitmap old = zoomed;
            zoomed = bitmap;
            zoomedPage = page;
            manualView.setPicture(bitmap, 0, 0, true);
            recycle(old);
        } else {
            if (Math.abs(page - currentPage) > 1) { recycle(bitmap); return; }
            pages.put(page, bitmap);
            if (page == currentPage) {
                if (!(manualView.isZoomed() && zoomedPage == page)) manualView.setPicture(bitmap, 0, 0, manualView.isZoomed());
            }
        }
        updateStatus();
    }

    private void zoomChanged(PageView view, boolean on) {
        if (view == manualView) {
            if (on) {
                ensurePages();
            } else {
                Bitmap fit = pages.get(currentPage);
                if (fit != null) manualView.setPicture(fit, 0, 0, true);
                dropZoomed();
            }
            updateStatus();
        }
        updatePageRow();
        markBookmarkDirty(false);
    }

    private void viewportPanned(PageView view) {
        if (view == manualView || view == map.view) {
            markBookmarkDirty(false);
        }
    }

    private void dropZoomed() {
        Bitmap old = zoomed;
        zoomed = null;
        zoomedPage = -1;
        if (old != null && manualView.shows(old)) {
            Bitmap fit = pages.get(currentPage);
            manualView.setPicture(fit, 0, 0, true);
        }
        recycle(old);
    }

    private void pageAreaResized() {
        if (closed) return;
        int w = manualView.getWidth(), h = manualView.getHeight();
        if (!LowerManualPager.rerender(renderedW, renderedH, w, h)) {
            manualView.invalidate();
            return;
        }
        renderedW = w;
        renderedH = h;
        generation++;
        pending.clear();
        dropZoomed();
        pages.clear();
        ensurePages();
    }

    /** Worker thread (or the close job): closes the renderer and its file once, forgets a folder's pages. */
    private void closePdf() {
        pageFiles = null;
        PdfRenderer r = renderer;
        renderer = null;
        if (r != null) {
            try { r.close(); } catch (RuntimeException ignored) { /* already closed */ }
        }
        ParcelFileDescriptor f = pdfFile;
        pdfFile = null;
        if (f != null) {
            try { f.close(); } catch (java.io.IOException | RuntimeException ignored) { /* already closed */ }
        }
    }

    // ---- pictures: the map and the box back

    /** A picture tab: its file, read once on the worker (power-of-two sampled under its caps), shown in its own view. */
    private final class Picture {
        final int tab, maxEdge;
        final long maxPixels;
        final String waiting;
        final PageView view;
        private String path;
        private boolean readable, failed, requested;
        private Bitmap bitmap;
        /** Bumped with every new path: a decode of an earlier one is dropped. */
        private int load;

        Picture(int tab, int maxEdge, long maxPixels, String waiting) {
            this.tab = tab;
            this.maxEdge = maxEdge;
            this.maxPixels = maxPixels;
            this.waiting = waiting;
            this.view = new PageView(getContext(), false, LowerManualPager.zoomFor(tab));
        }

        boolean available() { return readable && !failed; }

        void setPath(String next) {
            String clean = LowerManualPager.hasText(next) ? next : null;
            if (clean == null ? path == null : clean.equals(path)) return;
            drop();
            path = clean;
            readable = LowerManualPager.usableFile(clean);
            failed = false;
            requested = false;
            load++;
        }

        void setCached(String next, Bitmap cached, boolean keepPending) {
            path = next;
            readable = true;
            failed = false;
            requested = true;
            bitmap = cached;
            load++;
            view.setPicture(cached, cached.getWidth(), cached.getHeight(), false);
            if (!keepPending) view.clearPendingViewport();
            updateStatus();
        }

        void load() {
            if (closed || requested || bitmap != null || !available()) return;
            requested = true;
            final String file = path;
            final int token = load;
            final int slot = tab == LowerManualPager.MAP ? mapIndex : -1;
            submit(() -> decode(file, token, slot));
        }

        /** Worker thread. */
        private void decode(String file, int token, int slot) {
            if (closed) return;
            Bitmap read = null;
            try {
                BitmapFactory.Options bounds = new BitmapFactory.Options();
                bounds.inJustDecodeBounds = true;
                BitmapFactory.decodeFile(file, bounds);
                if (bounds.outWidth > 0 && bounds.outHeight > 0) {
                    BitmapFactory.Options options = new BitmapFactory.Options();
                    options.inSampleSize = LowerManualPager.sampleSize(bounds.outWidth, bounds.outHeight, maxEdge, maxPixels);
                    options.inPreferredConfig = Bitmap.Config.ARGB_8888;
                    read = BitmapFactory.decodeFile(file, options);
                }
            } catch (RuntimeException | OutOfMemoryError failed) {
                android.util.Log.w(TAG, "lower manual: " + LowerManualPager.TAB_NAMES[tab] + " picture not read: " + failed);
                read = null;
            }
            final Bitmap done = read;
            main.post(() -> decoded(done, token, slot));
        }

        private void decoded(Bitmap done, int token, int slot) {
            if (closed || token != load) { recycle(done); return; }
            if (done == null) {
                failed = true;
                refresh();
                return;
            }
            bitmap = done;
            if (tab == LowerManualPager.MAP && slot >= 0) {
                mapCache.put(slot, done);
            }
            view.setPicture(done, done.getWidth(), done.getHeight(), false);
            updateStatus();
            updatePageRow();
        }

        void drop() {
            view.setPicture(null, 0, 0, false);
            // Map bitmaps are owned and released by the bounded 2-image `mapCache`.
            if (tab != LowerManualPager.MAP) {
                recycle(bitmap);
            }
            bitmap = null;
        }
    }

    // ---- Guide and Trophies

    /** Loads the currently selected `.txt` / `.md` walkthrough file off disk on the `lower-manual` worker thread. */
    private void requestActiveGuideFile() {
        if (closed || guideFilePaths.length == 0) return;
        final String path = guideFilePaths[LowerManualPager.clampPage(guideFileIndex, guideFilePaths.length)];
        final int token = ++guideLoadToken;
        guideLoading = true;
        guideParsed = null;
        rebuildGuide();
        updatePageRow();
        submit(() -> {
            if (closed) return;
            String raw = LowerManualPager.readTextFileBounded(path, LowerManualPager.MAX_GUIDE_TEXT_BYTES);
            LowerManualPager.WalkthroughParsed parsed = raw == null ? null : LowerManualPager.parseWalkthrough(path, raw);
            main.post(() -> {
                if (closed || token != guideLoadToken) return;
                guideLoading = false;
                guideParsed = parsed;
                rebuildGuide();
                updatePageRow();
                if (pendingRestoreGuideLine > 0) {
                    final int target = pendingRestoreGuideLine;
                    pendingRestoreGuideLine = -1;
                    guideScroll.post(() -> scrollGuideToSourceLine(target));
                }
            });
        });
    }

    private void rebuildGuide() {
        guideColumn.removeAllViews();
        guideWalkthroughBody = null;
        guideCharOffsetByLine = new int[0];
        if (!title.isEmpty()) guideColumn.addView(text(getContext(), title, 22, fg, true), block(0));
        boolean hasAnyAbove = !title.isEmpty();
        if (guideFilePaths.length > 0) {
            String headingLabel = LowerManualPager.word(wordsGiven, LowerManualPager.W_WALKTHROUGH, "Walkthrough");
            String fileTitle = LowerManualPager.fileLabel(guideFilePaths[LowerManualPager.clampPage(guideFileIndex, guideFilePaths.length)]);
            String fullHead = fileTitle.isEmpty() ? headingLabel : headingLabel + " \u00b7 " + fileTitle;
            guideColumn.addView(heading(fullHead), block(hasAnyAbove ? px(18) : 0));
            hasAnyAbove = true;
            if (guideLoading) {
                guideColumn.addView(body("Loading..."), block(px(8)));
            } else if (guideParsed == null) {
                guideColumn.addView(body("Could not open this guide."), block(px(8)));
            } else {
                TextView wtView = buildWalkthroughView(guideParsed);
                guideWalkthroughBody = wtView;
                guideColumn.addView(wtView, block(px(10)));
            }
        }
        List<String[]> sections = LowerManualPager.guideSections(controlsText, noteText, infoText);
        for (int i = 0; i < sections.size(); i++) {
            String[] section = sections.get(i);
            boolean first = i == 0 && !hasAnyAbove;
            guideColumn.addView(heading(guideHeading(section[0])), block(first ? 0 : px(22)));
            String body = "Controls".equals(section[0]) ? LowerManualPager.controlLines(section[1]) : section[1];
            guideColumn.addView(body(body), block(px(8)));
        }
        noFocus(guideColumn);
    }

    private TextView buildWalkthroughView(LowerManualPager.WalkthroughParsed parsed) {
        SpannableStringBuilder sb = new SpannableStringBuilder();
        int totalSrc = Math.max(1, parsed.totalSourceLines);
        int[] offsets = new int[totalSrc];
        java.util.Arrays.fill(offsets, -1);
        int solidAccent = accent | 0xff000000;
        int mutedColor = alpha(fg, 0xb8);

        for (int i = 0; i < parsed.lines.length; i++) {
            LowerManualPager.WalkthroughLine wl = parsed.lines[i];
            int start = sb.length();
            if (wl.sourceLine >= 0 && wl.sourceLine < offsets.length && offsets[wl.sourceLine] < 0) {
                offsets[wl.sourceLine] = start;
            }
            if (wl.kind == LowerManualPager.KIND_RULE) {
                sb.append("\u2500\u2500\u2500\u2500\u2500\u2500\u2500\u2500\u2500\u2500\u2500\u2500");
                int end = sb.length();
                sb.setSpan(new ForegroundColorSpan(alpha(fg, 0x45)), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
            } else {
                sb.append(wl.text);
                int end = sb.length();
                if (end > start) {
                    if (wl.kind == LowerManualPager.KIND_H1) {
                        sb.setSpan(new ForegroundColorSpan(solidAccent), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                        sb.setSpan(new StyleSpan(Typeface.BOLD), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                        sb.setSpan(new RelativeSizeSpan(1.24f), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                    } else if (wl.kind == LowerManualPager.KIND_H2) {
                        sb.setSpan(new ForegroundColorSpan(solidAccent), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                        sb.setSpan(new StyleSpan(Typeface.BOLD), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                        sb.setSpan(new RelativeSizeSpan(1.12f), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                    } else if (wl.kind == LowerManualPager.KIND_H3 || wl.kind == LowerManualPager.KIND_TABLE_HEAD) {
                        sb.setSpan(new ForegroundColorSpan(solidAccent), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                        sb.setSpan(new StyleSpan(Typeface.BOLD), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                    } else if (wl.kind == LowerManualPager.KIND_CODE) {
                        sb.setSpan(new TypefaceSpan("monospace"), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                        sb.setSpan(new RelativeSizeSpan(0.92f), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                    } else if (wl.kind == LowerManualPager.KIND_QUOTE) {
                        sb.setSpan(new ForegroundColorSpan(mutedColor), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                        sb.setSpan(new StyleSpan(Typeface.ITALIC), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                    }
                }
            }
            if (i + 1 < parsed.lines.length) sb.append('\n');
        }
        int last = 0;
        for (int i = 0; i < offsets.length; i++) {
            if (offsets[i] < 0) offsets[i] = last;
            else last = offsets[i];
        }
        guideCharOffsetByLine = offsets;
        TextView tv = body("");
        tv.setText(sb);
        return tv;
    }

    private void scrollGuideToSourceLine(int sourceLine) {
        TextView tv = guideWalkthroughBody;
        if (tv == null || guideCharOffsetByLine.length == 0) return;
        Layout layout = tv.getLayout();
        if (layout == null) return;
        int clamped = Math.max(0, Math.min(guideCharOffsetByLine.length - 1, sourceLine));
        int charPos = Math.max(0, Math.min(tv.length(), guideCharOffsetByLine[clamped]));
        int layoutLine = layout.getLineForOffset(charPos);
        int targetY = Math.max(0, tv.getTop() + layout.getLineTop(layoutLine) - px(8));
        guideScroll.scrollTo(0, targetY);
    }

    private void onGuideScrolled(int scrollY) {
        if (closed || tab != LowerManualPager.GUIDE) return;
        TextView tv = guideWalkthroughBody;
        if (tv == null || guideCharOffsetByLine.length == 0) return;
        Layout layout = tv.getLayout();
        if (layout == null) return;
        int localY = Math.max(0, scrollY - tv.getTop());
        int layoutLine = layout.getLineForVertical(localY);
        int charOffset = layout.getLineStart(layoutLine);
        int srcLine = 0;
        for (int i = 0; i < guideCharOffsetByLine.length; i++) {
            if (guideCharOffsetByLine[i] <= charOffset) srcLine = i;
            else break;
        }
        if (srcLine != guideCurrentLine) {
            guideCurrentLine = srcLine;
            updatePageRow();
            markBookmarkDirty(false);
        }
    }

    // ---- Debounced Schema v2 bookmark save-back (0 UI/GL disk I/O)

    private void markBookmarkDirty(boolean immediate) {
        if (closed || bookmarkSink == null) return;
        bookmarkDirty = true;
        main.removeCallbacks(bookmarkFlushTask);
        if (immediate) {
            flushBookmarkNow();
        } else {
            main.postDelayed(bookmarkFlushTask, LowerManualPager.BOOKMARK_DEBOUNCE_MS);
        }
    }

    private void flushBookmarkNow() {
        main.removeCallbacks(bookmarkFlushTask);
        if (!bookmarkDirty || bookmarkSink == null) return;
        bookmarkDirty = false;
        LowerManualPager.Bookmark b = snapshotBookmark();
        String json = LowerManualPager.encodeBookmarkJson(b);
        if (json.equals(lastBookmarkSent)) return;
        lastBookmarkSent = json;
        try {
            bookmarkSink.save(json);
        } catch (RuntimeException failed) {
            android.util.Log.w(TAG, "lower manual: bookmark save failed: " + failed);
        }
    }

    private LowerManualPager.Bookmark snapshotBookmark() {
        LowerManualPager.Bookmark b = new LowerManualPager.Bookmark();
        b.tab = tab;
        b.manualPage = currentPage;
        b.manualZoomMilli = manualView.zoomMilli();
        b.manualPanXMilli = manualView.panXMilli();
        b.manualPanYMilli = manualView.panYMilli();
        b.mapIndex = mapIndex;
        if (mapPaths.length > 0) {
            b.activeMap = new File(mapPaths[LowerManualPager.clampPage(mapIndex, mapPaths.length)]).getName();
        }
        b.mapZoomMilli = map.view.zoomMilli();
        b.mapPanXMilli = map.view.panXMilli();
        b.mapPanYMilli = map.view.panYMilli();
        b.guideLine = guideCurrentLine;
        b.guideSubline = 0;
        if (guideFilePaths.length > 0) {
            b.activeGuide = new File(guideFilePaths[LowerManualPager.clampPage(guideFileIndex, guideFilePaths.length)]).getName();
        }
        return b;
    }

    private void releaseMapBitmap(Bitmap bitmap) {
        if (bitmap == null || map == null || map.view.shows(bitmap)) return;
        recycle(bitmap);
    }

    private void rebuildTrophies() {
        trophiesColumn.removeAllViews();
        if (!title.isEmpty()) trophiesColumn.addView(text(getContext(), title, 22, fg, true), block(0));
        trophiesColumn.addView(heading(tabName(LowerManualPager.TROPHIES)), block(title.isEmpty() ? 0 : px(22)));
        trophiesColumn.addView(body(LowerManualPager.tidy(achievementsText)), block(px(8)));
        noFocus(trophiesColumn);
    }

    /** A Guide section's heading ({@link LowerManualPager#guideSections}) in the words given. */
    private String guideHeading(String section) {
        if ("Controls".equals(section)) return LowerManualPager.word(wordsGiven, LowerManualPager.W_CONTROLS, section);
        if ("Note".equals(section)) return LowerManualPager.word(wordsGiven, LowerManualPager.W_NOTES, section);
        if ("About".equals(section)) return LowerManualPager.word(wordsGiven, LowerManualPager.W_ABOUT, section);
        return section;
    }

    private TextView heading(String words) {
        TextView view = text(getContext(), words, 13, accent | 0xff000000, true);
        view.setAllCaps(true);
        view.setLetterSpacing(0.08f);
        return view;
    }

    private TextView body(String words) {
        TextView view = text(getContext(), words, 17, fg, false);
        view.setLineSpacing(0f, 1.38f);
        return view;
    }

    @Override protected void onSizeChanged(int w, int h, int oldW, int oldH) {
        super.onSizeChanged(w, h, oldW, oldH);
        // A comfortable reading measure on a wide panel: the text column stays about 640 units wide.
        int side = Math.max(px(24), (w - px(640)) / 2);
        guideColumn.setPadding(side, px(20), side, px(28));
        trophiesColumn.setPadding(side, px(20), side, px(28));
    }

    // ---- views and helpers

    private int px(float units) { return LowerManualPager.px(units, u); }

    private static int alpha(int color, int a) { return (color & 0x00ffffff) | (a << 24); }

    private static void recycle(Bitmap bitmap) { if (bitmap != null && !bitmap.isRecycled()) bitmap.recycle(); }

    /** A page leaving the cache: recycled unless it is still on screen (then the GC takes it once replaced). */
    private void release(Bitmap bitmap) {
        if (bitmap == null || manualView == null || manualView.shows(bitmap) || bitmap == zoomed) return;
        recycle(bitmap);
    }

    private void submit(Runnable job) {
        if (closed) return;
        try {
            worker.execute(job);
        } catch (RejectedExecutionException gone) {
            android.util.Log.w(TAG, "lower manual: worker gone");
        }
    }

    /** The pad stays with the game: nothing in this tree can take the focus, by key or by touch. */
    static void noFocus(View view) {
        view.setFocusable(false);
        view.setFocusableInTouchMode(false);
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            group.setDescendantFocusability(ViewGroup.FOCUS_BLOCK_DESCENDANTS);
            for (int i = 0; i < group.getChildCount(); i++) noFocus(group.getChildAt(i));
        }
    }

    private LayoutParams frame(int margin) {
        LayoutParams p = new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT);
        p.setMargins(margin, margin, margin, margin);
        return p;
    }

    private static LinearLayout.LayoutParams wrap(int left) {
        LinearLayout.LayoutParams p = new LinearLayout.LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT);
        p.leftMargin = left;
        return p;
    }

    private static LinearLayout.LayoutParams block(int top) {
        LinearLayout.LayoutParams p = new LinearLayout.LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT);
        p.topMargin = top;
        return p;
    }

    private TextView text(Context context, String words, float size, int color, boolean bold) {
        TextView view = new TextView(context);
        view.setText(words);
        view.setTextColor(color);
        view.setTextSize(TypedValue.COMPLEX_UNIT_PX, size * u);
        view.setIncludeFontPadding(false);
        if (bold) view.setTypeface(Typeface.create(Typeface.DEFAULT, Typeface.BOLD));
        view.setFocusable(false);
        view.setFocusableInTouchMode(false);
        return view;
    }

    private LinearLayout textColumn(Context context) {
        LinearLayout column = new LinearLayout(context);
        column.setOrientation(LinearLayout.VERTICAL);
        return column;
    }

    private ScrollView scroller(Context context, LinearLayout column) {
        ScrollView scroll = new ScrollView(context);
        scroll.setFillViewport(true);
        scroll.setVerticalScrollBarEnabled(true);
        scroll.setScrollBarStyle(SCROLLBARS_INSIDE_OVERLAY);
        scroll.setOverScrollMode(OVER_SCROLL_IF_CONTENT_SCROLLS);
        scroll.addView(column, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT));
        scroll.setVisibility(GONE);
        return scroll;
    }

    /** A bar button: a rounded chip (`outlined`: a thin ring until selected) that never takes the focus. */
    private TextView button(Context context, String words, boolean outlined) {
        TextView view = text(context, words, LowerManualPager.BAR_TEXT, alpha(fg, 0xd8), false);
        view.setGravity(Gravity.CENTER);
        view.setMinHeight(px(36));
        view.setMinWidth(px(LowerManualPager.BUTTON_LEAST));
        view.setPadding(px(LowerManualPager.BUTTON_PAD), px(7), px(LowerManualPager.BUTTON_PAD), px(7));
        view.setSingleLine(true);
        view.setBackground(outlined ? chipBackground(false) : plainBackground());
        view.setClickable(true);
        // Clickable views on Android 8+ default to focusable: switch that off explicitly.
        view.setFocusable(false);
        view.setFocusableInTouchMode(false);
        return view;
    }

    /** A desk tile: a large, calm, easy target. Its label takes up to two lines broken between words; the row
     *  ({@link FitRow}) sizes it so it is never cut. Never takes the focus. */
    private TextView tile(Context context, String words, boolean quiet) {
        TextView view = text(context, words, LowerManualPager.TILE_TEXT, quiet ? alpha(fg, 0xb0) : fg, !quiet);
        view.setGravity(Gravity.CENTER);
        view.setMaxLines(LowerManualPager.TILE_LINES);
        view.setBreakStrategy(Layout.BREAK_STRATEGY_SIMPLE);
        view.setHyphenationFrequency(Layout.HYPHENATION_FREQUENCY_NONE);
        view.setPadding(px(LowerManualPager.TILE_PAD), px(LowerManualPager.TILE_PAD_V), px(LowerManualPager.TILE_PAD), px(LowerManualPager.TILE_PAD_V));
        StateListDrawable d = new StateListDrawable();
        int solid = accent | 0xff000000;
        d.addState(new int[]{android.R.attr.state_pressed}, rounded(alpha(solid, 0x66), solid));
        d.addState(new int[0], rounded(quiet ? 0 : alpha(solid, 0x1c), quiet ? alpha(fg, 0x33) : alpha(solid, 0x80)));
        view.setBackground(d);
        view.setClickable(true);
        view.setFocusable(false);
        view.setFocusableInTouchMode(false);
        return view;
    }

    private GradientDrawable rounded(int fill, int stroke) {
        GradientDrawable d = new GradientDrawable();
        d.setCornerRadius(px(18));
        d.setColor(fill);
        if (stroke != 0) d.setStroke(Math.max(1, Math.round(u)), stroke);
        return d;
    }

    private StateListDrawable chipBackground(boolean filled) {
        StateListDrawable d = new StateListDrawable();
        int solid = accent | 0xff000000;
        d.addState(new int[]{android.R.attr.state_pressed}, rounded(alpha(solid, 0xb0), 0));
        d.addState(new int[]{android.R.attr.state_selected}, rounded(solid, 0));
        d.addState(new int[0], filled ? rounded(solid, 0) : rounded(0, alpha(fg, 0x40)));
        return d;
    }

    private StateListDrawable plainBackground() {
        StateListDrawable d = new StateListDrawable();
        d.addState(new int[]{android.R.attr.state_pressed}, rounded(alpha(fg, 0x22), 0));
        d.addState(new int[0], rounded(0, 0));
        return d;
    }

    /** A row whose labels always fit, never cut: the desk's tiles or the reading bar. Before it is measured it works out
     *  the text size its shown labels share and the room around them ({@link LowerManualPager#deskTiles},
     *  {@link LowerManualPager#readingBar}); padding and gaps shrink along with the text. */
    private final class FitRow extends LinearLayout {
        private final boolean tileRow;
        /** The size and labels last fitted: nothing is set again while they stay the same. */
        private String fitted = "";

        FitRow(Context context, boolean tileRow) {
            super(context);
            this.tileRow = tileRow;
        }

        @Override protected void onMeasure(int widthSpec, int heightSpec) {
            int w = MeasureSpec.getSize(widthSpec);
            int h = MeasureSpec.getMode(heightSpec) == MeasureSpec.UNSPECIFIED ? 0 : MeasureSpec.getSize(heightSpec);
            if (MeasureSpec.getMode(widthSpec) != MeasureSpec.UNSPECIFIED && w > 0) {
                if (tileRow) fitTiles(w, h); else fitBar(w);
            }
            super.onMeasure(widthSpec, heightSpec);
        }

        private boolean same(int w, int h, List<TextView> shown) {
            StringBuilder key = new StringBuilder().append(w).append('x').append(h);
            for (TextView view : shown) key.append('\n').append(view.getText());
            String now = key.toString();
            if (now.equals(fitted)) return true;
            fitted = now;
            return false;
        }

        private void fitTiles(int w, int h) {
            List<TextView> shown = new ArrayList<>();
            for (TextView tile : tiles) if (tile.getVisibility() != GONE) shown.add(tile);
            if (shown.isEmpty() || same(w, h, shown)) return;
            LowerManualPager.Fit fit = LowerManualPager.deskTiles(words(shown), w, h, u, measure);
            int margin = LowerManualPager.shrink(px(LowerManualPager.TILE_MARGIN), fit.scale);
            int pad = LowerManualPager.shrink(px(LowerManualPager.TILE_PAD), fit.scale);
            for (int i = 0; i < shown.size(); i++) {
                TextView tile = shown.get(i);
                LinearLayout.LayoutParams at = (LinearLayout.LayoutParams) tile.getLayoutParams();
                at.width = Math.max(0, fit.widths[i] - 2 * margin);
                at.weight = 0f;
                at.leftMargin = margin;
                at.rightMargin = margin;
                tile.setPadding(pad, tile.getPaddingTop(), pad, tile.getPaddingBottom());
                tile.setTextSize(TypedValue.COMPLEX_UNIT_PX, fit.size);
            }
        }

        private void fitBar(int w) {
            List<TextView> shown = new ArrayList<>();
            if (desk.getVisibility() != GONE) shown.add(desk);
            List<TextView> tabs = new ArrayList<>();
            for (TextView chip : chips) if (chip.getVisibility() != GONE) tabs.add(chip);
            shown.addAll(tabs);
            if (cycle.getVisibility() != GONE) shown.add(cycle);
            if (same(w, 0, shown)) return;
            LowerManualPager.Fit fit = LowerManualPager.readingBar(
                desk.getVisibility() != GONE ? desk.getText().toString() : null, words(tabs),
                cycle.getVisibility() != GONE ? cycle.getText().toString() : null, w, u, measure);
            int pad = LowerManualPager.shrink(px(LowerManualPager.BUTTON_PAD), fit.scale);
            int least = LowerManualPager.shrink(px(LowerManualPager.BUTTON_LEAST), fit.scale);
            int gap = LowerManualPager.shrink(px(LowerManualPager.BAR_GAP), fit.scale);
            int tabGap = LowerManualPager.shrink(px(LowerManualPager.TAB_GAP), fit.scale);
            List<TextView> all = new ArrayList<>();
            all.add(desk);
            for (TextView chip : chips) all.add(chip);
            all.add(cycle);
            for (TextView button : all) {
                button.setTextSize(TypedValue.COMPLEX_UNIT_PX, fit.size);
                button.setPadding(pad, button.getPaddingTop(), pad, button.getPaddingBottom());
                button.setMinWidth(least);
            }
            for (int i = 0; i < tabs.size(); i++) ((LinearLayout.LayoutParams) tabs.get(i).getLayoutParams()).leftMargin = i == 0 ? 0 : tabGap;
            ((LinearLayout.LayoutParams) chipScroll.getLayoutParams()).leftMargin = gap;
            ((LinearLayout.LayoutParams) cycle.getLayoutParams()).leftMargin = gap;
        }

        private String[] words(List<TextView> views) {
            String[] out = new String[views.size()];
            for (int i = 0; i < out.length; i++) out[i] = views.get(i).getText().toString();
            return out;
        }
    }

    /** The desk picture fitted whole (centre inside) with a thin frame, a little darker than drawn: calm on an OLED panel
     *  next to the game. */
    /** The companion deck's picture, drawn 1:1 (it is painted at this view's size; an older size is fitted whole); a
     *  lift that wasn't a drag goes to the deck as a tap in the picture's pixels. Never focusable. */
    private final class CompanionView extends View {
        private final Paint paint = new Paint(Paint.FILTER_BITMAP_FLAG);
        private final RectF dst = new RectF();
        private final float slop;
        private float downX, downY;
        private boolean tracking;
        /** The picture last drawn on the panel and its generation: a tap goes with these, never with a newer picture
         *  not drawn yet. */
        private Bitmap drawn;
        private long drawnGen;

        CompanionView(Context context) {
            super(context);
            setBackgroundColor(Color.BLACK);
            setFocusable(false);
            setFocusableInTouchMode(false);
            slop = ViewConfiguration.get(context).getScaledTouchSlop() * 2f;
        }

        @Override protected void onSizeChanged(int w, int h, int oldW, int oldH) {
            super.onSizeChanged(w, h, oldW, oldH);
            tellCompanion();
        }

        /** Where the picture stands in the view: whole, centred. */
        private boolean place(Bitmap b) {
            float k = LowerManualPager.fitScale(b.getWidth(), b.getHeight(), getWidth(), getHeight());
            if (k <= 0f) return false;
            float dw = b.getWidth() * k, dh = b.getHeight() * k;
            dst.set((getWidth() - dw) / 2f, (getHeight() - dh) / 2f, (getWidth() + dw) / 2f, (getHeight() + dh) / 2f);
            return true;
        }

        @Override protected void onDraw(Canvas canvas) {
            Bitmap b = companionPicture;
            drawn = null;
            if (b == null || b.isRecycled() || !place(b)) return;
            canvas.drawBitmap(b, null, dst, paint);
            if (paused) {
                canvas.drawColor(Color.argb(0x78, 0, 0, 0));
            }
            drawn = b;
            drawnGen = companionGen;
        }

        @Override public boolean onTouchEvent(MotionEvent e) {
            if (paused) return true;
            int action = e.getActionMasked();
            if (action == MotionEvent.ACTION_DOWN) {
                downX = e.getX();
                downY = e.getY();
                tracking = true;
                return true;
            }
            if (action == MotionEvent.ACTION_CANCEL) tracking = false;
            if (action != MotionEvent.ACTION_UP || !tracking) return true;
            tracking = false;
            if (Math.abs(e.getX() - downX) > slop || Math.abs(e.getY() - downY) > slop) return true;
            // The picture the finger saw: the one last drawn (a newer one not drawn yet is not what was tapped).
            Bitmap b = drawn;
            long generation = drawnGen;
            CompanionDeck deck = companionDeck;
            if (b == null || b.isRecycled() || deck == null || !place(b)) return true;
            float k = b.getWidth() / dst.width();
            try {
                deck.tap(generation, (e.getX() - dst.left) * k, (e.getY() - dst.top) * k);
            } catch (RuntimeException failed) {
                android.util.Log.w(TAG, "lower manual: companion tap failed: " + failed);
            }
            return true;
        }
    }

    private final class DeskView extends View {
        private final Paint paint = new Paint(Paint.FILTER_BITMAP_FLAG | Paint.ANTI_ALIAS_FLAG);
        private final Paint frame = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final RectF dst = new RectF();

        DeskView(Context context) {
            super(context);
            float dim = 0.82f;
            paint.setColorFilter(new ColorMatrixColorFilter(new ColorMatrix(new float[]{
                dim, 0, 0, 0, 0,
                0, dim, 0, 0, 0,
                0, 0, dim, 0, 0,
                0, 0, 0, 1, 0})));
            frame.setStyle(Paint.Style.STROKE);
            frame.setStrokeWidth(Math.max(1f, u));
            frame.setColor(alpha(fg, 0x26));
            setFocusable(false);
            setFocusableInTouchMode(false);
        }

        @Override protected void onDraw(Canvas canvas) {
            Bitmap b = deskPicture;
            if (b == null || b.isRecycled()) return;
            float pad = px(14);
            float w = getWidth() - 2 * pad, h = getHeight() - 2 * pad;
            // The playing desk is painted for this place: it fills it (its edges cut a little for the padding), an
            // older or other-shaped picture is fitted whole.
            float scale = LowerManualPager.deskScale(b.getWidth(), b.getHeight(), w, h);
            if (scale <= 0f) return;
            float dw = b.getWidth() * scale, dh = b.getHeight() * scale;
            float left = pad + (w - dw) / 2f, top = pad + (h - dh) / 2f;
            dst.set(left, top, left + dw, top + dh);
            canvas.save();
            canvas.clipRect(Math.max(pad, left), Math.max(pad, top), Math.min(pad + w, left + dw), Math.min(pad + h, top + dh));
            canvas.drawBitmap(b, null, dst, paint);
            canvas.restore();
            dst.intersect(pad, pad, pad + w, pad + h);
            canvas.drawRect(dst, frame);
            if (paused) {
                canvas.drawColor(Color.argb(0x78, 0, 0, 0));
            }
        }
    }

    /** A picture fitted whole into the view; supports continuous two-finger Pinch-to-Zoom (`1.0x..=4.0x`),
     *  double-tap toggle around the tapped point, smooth pan within bounds when zoomed, and horizontal swipe
     *  switching at `1.0x` on manuals and multi-map collections. */
    private final class PageView extends View {
        private final boolean turnsPages;
        private final float maxZoom;
        private final Paint paint = new Paint(Paint.FILTER_BITMAP_FLAG | Paint.ANTI_ALIAS_FLAG);
        private final Paint edge = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final RectF dst = new RectF();
        private final float slop;
        private final ScaleGestureDetector pinch;
        private Bitmap picture;
        private float pictureW, pictureH;
        private float zoom = 1f, offX, offY;
        private float downX, downY, lastX, lastY;
        private long downAt, lastTapUp;
        private float lastTapX, lastTapY;
        private boolean dragging, tracking, pinching;
        private boolean hasPendingViewport;
        private int pendingZoomMilli = 1000, pendingPanXMilli = 500, pendingPanYMilli = 500;

        PageView(Context context, boolean turnsPages, float maxZoom) {
            super(context);
            this.turnsPages = turnsPages;
            this.maxZoom = maxZoom;
            this.slop = ViewConfiguration.get(context).getScaledTouchSlop();
            edge.setStyle(Paint.Style.STROKE);
            edge.setStrokeWidth(Math.max(1f, u));
            edge.setColor(alpha(fg, 0x30));
            setFocusable(false);
            setFocusableInTouchMode(false);
            this.pinch = new ScaleGestureDetector(context, new ScaleGestureDetector.SimpleOnScaleGestureListener() {
                @Override public boolean onScaleBegin(ScaleGestureDetector detector) {
                    if (!hasPicture()) return false;
                    pinching = true;
                    tracking = false;
                    return true;
                }

                @Override public boolean onScale(ScaleGestureDetector detector) {
                    if (!hasPicture()) return false;
                    float factor = detector.getScaleFactor();
                    if (Float.isNaN(factor) || Float.isInfinite(factor) || factor <= 0f) return true;
                    float nextZoom = LowerManualPager.clampZoom(zoom * factor);
                    if (Math.abs(nextZoom - zoom) > 0.001f) {
                        offX = LowerManualPager.pinchOffset(detector.getFocusX(), offX, zoom, nextZoom, fitW(), getWidth());
                        offY = LowerManualPager.pinchOffset(detector.getFocusY(), offY, zoom, nextZoom, fitH(), getHeight());
                        zoom = nextZoom;
                        invalidate();
                        updatePageRow();
                    }
                    return true;
                }

                @Override public void onScaleEnd(ScaleGestureDetector detector) {
                    pinching = false;
                    clamp();
                    invalidate();
                    zoomChanged(PageView.this, isZoomed());
                }
            });
        }

        boolean hasPicture() { return picture != null && !picture.isRecycled(); }
        boolean shows(Bitmap bitmap) { return bitmap != null && picture == bitmap; }
        boolean isZoomed() { return zoom > 1.01f; }
        float currentZoom() { return zoom; }

        void setPendingViewport(int zoomMilli, int panXMilli, int panYMilli) {
            hasPendingViewport = true;
            pendingZoomMilli = zoomMilli;
            pendingPanXMilli = panXMilli;
            pendingPanYMilli = panYMilli;
            applyPendingIfReady();
        }

        void clearPendingViewport() { hasPendingViewport = false; }

        int zoomMilli() {
            return hasPendingViewport ? pendingZoomMilli : LowerManualPager.zoomToMilli(zoom);
        }

        int panXMilli() {
            if (hasPendingViewport) return pendingPanXMilli;
            return LowerManualPager.panToMilli(offX, fitW() * zoom, getWidth());
        }

        int panYMilli() {
            if (hasPendingViewport) return pendingPanYMilli;
            return LowerManualPager.panToMilli(offY, fitH() * zoom, getHeight());
        }

        private void applyPendingIfReady() {
            if (!hasPendingViewport || !hasPicture() || getWidth() <= 0 || getHeight() <= 0) return;
            zoom = LowerManualPager.milliToZoom(pendingZoomMilli);
            offX = LowerManualPager.milliToPan(pendingPanXMilli, fitW() * zoom, getWidth());
            offY = LowerManualPager.milliToPan(pendingPanYMilli, fitH() * zoom, getHeight());
            hasPendingViewport = false;
            clamp();
            invalidate();
            updatePageRow();
        }

        /** `keepView`: the same content at another resolution, so zoom and pan stay where they are. */
        void setPicture(Bitmap bitmap, float logicalW, float logicalH, boolean keepView) {
            picture = bitmap;
            if (bitmap != null) {
                pictureW = logicalW > 0 ? logicalW : bitmap.getWidth();
                pictureH = logicalH > 0 ? logicalH : bitmap.getHeight();
            }
            if (!keepView) zoom = 1f;
            if (hasPendingViewport) {
                applyPendingIfReady();
            } else {
                clamp();
                invalidate();
            }
        }

        void resetZoom() {
            zoom = 1f;
            clamp();
            invalidate();
        }

        private float fitW() { return pictureW * LowerManualPager.fitScale(pictureW, pictureH, getWidth(), getHeight()); }
        private float fitH() { return pictureH * LowerManualPager.fitScale(pictureW, pictureH, getWidth(), getHeight()); }

        private void clamp() {
            offX = LowerManualPager.clampPan(offX, fitW() * zoom, getWidth());
            offY = LowerManualPager.clampPan(offY, fitH() * zoom, getHeight());
        }

        @Override protected void onSizeChanged(int w, int h, int oldW, int oldH) {
            super.onSizeChanged(w, h, oldW, oldH);
            applyPendingIfReady();
            clamp();
            if (turnsPages && w > 0 && h > 0) post(LowerManualView.this::pageAreaResized);
        }

        @Override protected void onDraw(Canvas canvas) {
            Bitmap b = picture;
            if (b == null || b.isRecycled() || getWidth() <= 0) return;
            dst.set(offX, offY, offX + fitW() * zoom, offY + fitH() * zoom);
            canvas.drawBitmap(b, null, dst, paint);
            canvas.drawRect(dst, edge);
        }

        @Override public boolean onTouchEvent(MotionEvent e) {
            if (closed) return false;
            pinch.onTouchEvent(e);
            if (pinching || pinch.isInProgress()) {
                tracking = false;
                return true;
            }
            switch (e.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    downX = lastX = e.getX();
                    downY = lastY = e.getY();
                    downAt = e.getEventTime();
                    dragging = false;
                    tracking = true;
                    if (getParent() != null) getParent().requestDisallowInterceptTouchEvent(true);
                    return true;
                case MotionEvent.ACTION_POINTER_DOWN:
                    tracking = false; // two fingers: pinch detector owns this gesture
                    return true;
                case MotionEvent.ACTION_MOVE:
                    if (e.getPointerCount() > 1) return true;
                    if (Math.abs(e.getX() - downX) > slop || Math.abs(e.getY() - downY) > slop) dragging = true;
                    if (dragging && isZoomed()) {
                        offX += e.getX() - lastX;
                        offY += e.getY() - lastY;
                        clamp();
                        invalidate();
                    }
                    lastX = e.getX();
                    lastY = e.getY();
                    return true;
                case MotionEvent.ACTION_UP:
                    if (dragging && isZoomed()) {
                        viewportPanned(this);
                    } else if (tracking) {
                        lifted(e);
                    }
                    tracking = false;
                    return true;
                case MotionEvent.ACTION_CANCEL:
                    tracking = false;
                    return true;
                default:
                    return true;
            }
        }

        private void lifted(MotionEvent e) {
            if (!hasPicture()) return;
            float x = e.getX(), y = e.getY();
            long at = e.getEventTime();
            boolean swipeable = turnsPages || (this == map.view && mapPaths.length > 1);
            int g = LowerManualPager.gesture(x - downX, y - downY, at - downAt, slop, x,
                swipeable ? getWidth() : 0f, isZoomed());
            if (!swipeable && g != LowerManualPager.G_TAP) return;
            if (g == LowerManualPager.G_NEXT) {
                lastTapUp = 0;
                if (turnsPages) turn(1); else turnMap(1);
                return;
            }
            if (g == LowerManualPager.G_PREV) {
                lastTapUp = 0;
                if (turnsPages) turn(-1); else turnMap(-1);
                return;
            }
            if (g != LowerManualPager.G_TAP) { lastTapUp = 0; return; }
            if (LowerManualPager.doubleTap(lastTapUp, lastTapX, lastTapY, at, x, y, slop)) {
                lastTapUp = 0;
                toggleZoom(x, y);
            } else {
                lastTapUp = at;
                lastTapX = x;
                lastTapY = y;
            }
        }

        private void toggleZoom(float x, float y) {
            float to = isZoomed() ? 1f : maxZoom;
            offX = LowerManualPager.zoomOffset(x, offX, zoom, to, fitW(), getWidth());
            offY = LowerManualPager.zoomOffset(y, offY, zoom, to, fitH(), getHeight());
            zoom = to;
            invalidate();
            zoomChanged(this, isZoomed());
        }
    }
}
