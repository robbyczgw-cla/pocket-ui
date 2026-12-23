package xyz.pocketui.app;

import android.app.Activity;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Rect;
import android.hardware.display.DisplayManager;
import android.view.Display;
import android.view.MotionEvent;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.widget.FrameLayout;

/** Our player's second display on a dual-screen handheld (docs/ANDROID-DUAL-SCREEN.md; `src/lower_deck.rs`,
 *  `src/ds_dual.rs`): one Presentation there for the whole game, never two competing ones.
 *
 *  - One-screen games: black while playing, the paused deck the handheld view painted for this game under the pause menu,
 *    with its controls on the menu's main page: Continue, the first four save slots with their saved pictures as they
 *    are now (read here from the paths `nativeLowerSlots` gives), `nativeLowerState` / `nativeLowerTap`.
 *  - DS games: the DS's other screen drawn by the player's GL thread into this window's SurfaceView (`player_dual.rs`,
 *    60 Hz vote, stylus touches via `nativeDsTouch`), and under the pause menu that screen dimmed with the deck's
 *    controls over it (and Swap screens), so where the game stands stays in sight; straight back to the live DS surface
 *    on Continue / Resume.
 *  - Lower screen Off on a built-in lower panel: black the whole game (no DS split, no pause deck, no Android launcher).
 *  - While playing a one-screen game (Settings › Screen & sound › While playing, `lower_deck::LowerPlayMode`): the
 *    lower screen is {@link LowerManualView}, the whole companion. Console desk (`shows` 3) starts on the calm desk (the
 *    paused deck's calm picture) with a tile for each thing the game has (Manual, Map, Box, Guide, Achievements) and
 *    Screen off (black until a tap); Manual & notes (`shows` 4) starts on the first of them, on the desk when it has
 *    none. None of these taps reaches the game: no pause, no Continue, no save slot. The pause shows the paused deck
 *    as before and Continue comes back to the same tab, page and zoom.
 *  - The companion's home there is the companion deck the player paints (`src/companion_deck.rs`, `player_lower.rs`):
 *    the save slots with Save and Load (a second tap for Load and for Save over a save), Fast forward, Screenshot,
 *    Mute, Pause menu, Screen off and the live achievements. Its taps go to the player's GL thread
 *    (`nativeCompanionTap`); its picture comes after a frame that changed it ({@link #COMPANION},
 *    `nativeCompanionPixels`, read on a thread of its own). Never for a DS game: the panel is the game's there.
 *
 *  The Presentation never takes the focus (`FLAG_NOT_FOCUSABLE`), so the pad stays with the game above; if another
 *  display's window steals it while the game stays resumed, {@link #topResumed} reclaims it. It goes with the player's
 *  stop and comes back with its start. */
final class PlayerSecond implements DisplayManager.DisplayListener {
    private static final String TAG = "PocketMvp";
    /** The launch's extras (SecondDisplay.handOff). */
    static final String DISPLAY = "lowerDisplay", MODE = "lowerMode", PICTURE = "lowerPicture";
    /** While playing's reading (src/lower_reading.rs `EXTRAS`, in its order): the manual (a folder of page pictures
     *  `001.jpg`... or a PDF), the box back, the player's note, the title, the description, the controls, the
     *  achievements (`[x]`/`[ ]` lines), the primary map, multi-map paths, walkthrough file paths, initial Schema v2
     *  bookmark JSON, and game identity key. Empty where the game has none. */
    static final String[] READING = {
        "lowerManual", "lowerBoxBack", "lowerNote", "lowerTitle", "lowerInfo", "lowerControls",
        "lowerAchievements", "lowerMap", "lowerMaps", "lowerGuideFiles", "lowerBookmark", "lowerGameKey"
    };
    private static final int R_MANUAL = 0, R_BOX = 1, R_NOTE = 2, R_TITLE = 3, R_INFO = 4, R_CONTROLS = 5,
        R_ACHIEVEMENTS = 6, R_MAP = 7, R_MAPS = 8, R_GUIDE_FILES = 9, R_BOOKMARK = 10, R_GAME_KEY = 11;
    /** The theme's page background, text and accent, opaque ARGB ints (`lower_reading::COLOUR_EXTRAS`). */
    static final String[] COLOURS = {"lowerBg", "lowerFg", "lowerAccent"};
    /** The words shown, translated, one per line (`lower_reading::LABELS`; LowerManualView.setLabels). */
    static final String LABELS = "lowerLabels";
    /** `lower_deck::Shows` while playing: the calm desk, the game's reading. */
    static final int PLAY_DECK = 3, PLAY_MANUAL = 4;
    /** As `SecondDisplay`'s QA override: an emulator's or overlay's display counts as a built-in panel below or above. */
    private static final String FORCE_PROP = "debug.pocketui.second";

    static native int nativeDsDisplays(String table, String make, String model, String force, String settings, int ownDisplay);
    static native void nativeDsFailed();
    /** The surface's generation (player_dual.rs): handed back with its touches and when it goes, so a late callback of an
     *  earlier surface never touches the one there now. 0: no window for it. */
    static native long nativeDsSurface(android.view.Surface surface, int w, int h);
    static native void nativeDsSurfaceGone(long generation);
    /** GL thread only (queued by {@link #gl}): a finger on surface `generation`, phase 0 down, 1 move, 2 up, 3 cancel. */
    static native boolean nativeDsTouch(long generation, int id, float x, float y, int phase);

    /** A finger lifted on the pause deck: fractions of the picture as shown, and the fingerprint of the slots it showed
     *  (PlayerActivity hands it to the GL thread; a tap on slots that changed since does nothing). */
    interface Taps { void tap(float x, float y, long slots); }
    /** `nativeLowerState`'s bit: the slots changed, ask for them again (lower_deck::SLOTS_CHANGED). */
    static final int SLOTS_CHANGED = 0x10;
    /** `nativeLowerState`'s bit: the companion deck has a new picture ({@link #companionChanged}). */
    static final int COMPANION = 0x20;
    /** `nativeLowerState`'s bit: the pause menu is open above (lower_deck::PAUSED). */
    static final int PAUSED = 0x40;

    /** The companion deck (player_lower.rs): its place and the game's first reading tab, a tap (GL thread both; the tap
     *  answers 2 for the reading, 3 for Screen off), its last picture (width, height, then ARGB pixels; any thread) and
     *  its end. */
    static native void nativeCompanionOpen(int w, int h, float xdpi, float ydpi, int dpi, int reading);
    /** `generation`: the picture's on the panel (its {@link LowerManualView.CompanionDeck#tap}); a tap on an older one
     *  does nothing. */
    static native int nativeCompanionTap(long generation, float x, float y);
    static native int[] nativeCompanionPixels();
    static native void nativeCompanionClose();
    /** Async Schema v2 reading bookmark save-back (player_lower.rs `guide-bookmark-io` thread; zero UI/GL I/O). */
    static native void nativeSaveGuideBookmark(String gameKey, String bookmarkJson);
    /** Reads the companion deck's pictures off the GL and UI threads, one at a time. */
    private final java.util.concurrent.ExecutorService companionReader = java.util.concurrent.Executors.newSingleThreadExecutor(r -> {
        Thread t = new Thread(r, "lower-companion");
        t.setDaemon(true);
        return t;
    });
    /** The four slots the deck shows (lower_deck::SLOTS). */
    private static final int SLOTS = 4;
    /** How dark the split DS screen goes under the pause's controls (0-255). */
    private static final int DIM = 0xb4;

    private final Activity activity;
    private final DisplayManager displays;
    private final boolean ds;
    private final int lowerDisplayId;
    final String mode, picture;
    private final String settings;
    /** While playing's reading (READING order, never null) and the theme's colours and words. */
    private final String[] reading;
    private final int bg, fg, accent;
    private final String[] labels;
    private final Taps taps;
    /** Runs a task on the player's GL thread and asks for a frame. */
    private final java.util.function.Consumer<Runnable> gl;
    /** UI thread; read on the GL thread by {@link #companionChanged}. */
    private volatile Window window;
    private String lastTable;
    private int lastOwnDisplay = -1;
    private boolean listening;
    /** 0 black / live DS surface, 1 the paused deck, 2 the paused deck with Continue (`lower_deck::Shows::code`). UI thread. */
    private int shows;
    /** Whether the upper pause menu is open: dims and locks Console desk while keeping Manual & notes readable. UI thread. */
    private boolean paused;
    /** The calm paused deck, the pixels that differ with its controls, with Swap screens and with filled slot labels
     *  (read on a thread of their own), and where the slots' pictures go. */
    private volatile Bitmap base, patch, swapPatch;
    /** The companion's desk while the game is played (the table at rest, no card), its own picture in the file; null
     *  without one, and the calm paused deck stands in. */
    private volatile Bitmap playDesk;
    /** The paused deck's file is still being read: the companion waits for its desk picture (or for knowing there is none). */
    private volatile boolean deckPending;
    private volatile Rect patchAt, swapAt;
    private volatile Rect[] slotPics, filledLabelAt;
    private volatile Bitmap[] filledLabels;
    /** The slots as shown, one snapshot: never the pictures of one answer with the saves of another. UI thread writes. */
    private volatile Slots slotsShown;
    /** The last answer asked to be read: an older one that finishes later is dropped. UI thread. */
    private int slotsAsked;

    /** The slots as `nativeLowerSlots` gave them at once: their fingerprint (handed back with a tap), which hold a save,
     *  and the saved pictures read for them (null: none). */
    private static final class Slots {
        final long print;
        final boolean[] filled;
        final Bitmap[] pictures;
        Slots(long print, boolean[] filled, Bitmap[] pictures) { this.print = print; this.filled = filled; this.pictures = pictures; }
    }

    private PlayerSecond(
        Activity activity,
        boolean ds,
        int lowerDisplayId,
        String mode,
        String picture,
        String settings,
        Taps taps,
        java.util.function.Consumer<Runnable> gl,
        Intent intent
    ) {
        this.activity = activity;
        this.reading = new String[READING.length];
        for (int i = 0; i < READING.length; i++) {
            String v = intent.getStringExtra(READING[i]);
            reading[i] = v == null ? "" : v;
        }
        this.bg = intent.getIntExtra(COLOURS[0], Color.BLACK);
        this.fg = intent.getIntExtra(COLOURS[1], Color.WHITE);
        this.accent = intent.getIntExtra(COLOURS[2], 0xffffc857);
        String said = intent.getStringExtra(LABELS);
        this.labels = said == null ? new String[0] : said.split("\n", -1);
        this.displays = (DisplayManager) activity.getSystemService(android.content.Context.DISPLAY_SERVICE);
        this.ds = ds;
        this.lowerDisplayId = lowerDisplayId;
        this.mode = mode;
        this.picture = picture;
        this.settings = settings;
        this.taps = taps;
        this.gl = gl;
    }

    /** For the launch `intent`, or null when neither a DS split nor a lower display applies. */
    static PlayerSecond from(
        Activity activity,
        Intent intent,
        String settings,
        Taps taps,
        java.util.function.Consumer<Runnable> gl
    ) {
        String sys = intent.getStringExtra("system");
        String core = intent.getStringExtra("core");
        boolean ds = "nds".equals(sys) || "3ds".equals(sys) || ("gba".equals(sys) && core != null && core.endsWith("/libgba_ds_libretro.so"));
        int id = intent.getIntExtra(DISPLAY, -1);
        String mode = intent.getStringExtra(MODE);
        if (mode == null) mode = "";
        if (!ds && (id < 0 || mode.isEmpty())) return null;
        String picture = intent.getStringExtra(PICTURE);
        if (picture == null) picture = "";
        PlayerSecond second = new PlayerSecond(activity, ds, id, mode, picture, settings == null ? "" : settings, taps, gl, intent);
        // Every mode but Lower screen Off ("dark") has the paused deck (`lower_deck::Mode::has_deck`).
        if (!picture.isEmpty() && ("deck".equals(mode) || "play_deck".equals(mode) || "play_manual".equals(mode))) {
            second.deckPending = true;
            new Thread(second::read, "lower-deck").start();
        }
        return second;
    }

    /** The view's file (src/lower_deck.rs `Picture::encode_with_desk`): "PUILOW04", width, height, seventeen rectangles
     *  (Continue, the controls' patch, Swap screens, its patch, the four slots, their pictures, the four filled-slot label
     *  patches, and the playing desk), the calm picture, the controls' patch's pixels, Swap's, each slot's filled-label
     *  patch, and the playing desk whole; little-endian, 0xAARRGGBB.
     *  Taps are hit-tested in Rust; the slots' pictures and filled labels are drawn here. */
    private void read() {
        try {
            java.nio.ByteBuffer b = java.nio.ByteBuffer.wrap(java.nio.file.Files.readAllBytes(new java.io.File(picture).toPath())).order(java.nio.ByteOrder.LITTLE_ENDIAN);
            byte[] magic = new byte[8];
            b.get(magic);
            if (!"PUILOW04".equals(new String(magic, java.nio.charset.StandardCharsets.US_ASCII))) throw new java.io.IOException("not a paused deck");
            int w = b.getInt(), h = b.getInt();
            Rect[] rects = new Rect[17];
            for (int i = 0; i < rects.length; i++) {
                int x = b.getInt(), y = b.getInt(), rw = b.getInt(), rh = b.getInt();
                rects[i] = rw > 0 && rh > 0 ? new Rect(x, y, x + rw, y + rh) : null;
            }
            int[] pixels = new int[w * h];
            b.asIntBuffer().get(pixels);
            b.position(b.position() + 4 * w * h);
            Bitmap made = Bitmap.createBitmap(pixels, w, h, Bitmap.Config.ARGB_8888);
            patch = part(b, rects[1]);
            patchAt = rects[1];
            swapPatch = part(b, rects[3]);
            swapAt = rects[3];
            Rect[] pics = new Rect[SLOTS];
            Rect[] labelRects = new Rect[SLOTS];
            Bitmap[] labelParts = new Bitmap[SLOTS];
            boolean all = true;
            for (int i = 0; i < SLOTS; i++) { pics[i] = rects[4 + SLOTS + i]; all &= pics[i] != null; }
            for (int i = 0; i < SLOTS; i++) {
                labelRects[i] = rects[4 + 2 * SLOTS + i];
                labelParts[i] = part(b, labelRects[i]);
            }
            Bitmap desk = part(b, rects[16]);
            slotPics = all ? pics : null;
            filledLabelAt = labelRects;
            filledLabels = labelParts;
            playDesk = desk;
            base = made;
        } catch (java.io.IOException | RuntimeException | OutOfMemoryError e) {
            android.util.Log.w(TAG, "lower display: no paused deck, black under the pause", e);
        } finally {
            deckPending = false;
            activity.runOnUiThread(this::redraw);
        }
    }

    /** The next patch of the file, `at` large (null for none). */
    private static Bitmap part(java.nio.ByteBuffer b, Rect at) {
        if (at == null) return null;
        int[] px = new int[at.width() * at.height()];
        b.asIntBuffer().get(px);
        b.position(b.position() + 4 * px.length);
        return Bitmap.createBitmap(px, at.width(), at.height(), Bitmap.Config.ARGB_8888);
    }

    /** The slots as `nativeLowerSlots` gives them (lower_deck::slot_snapshot: the fingerprint, then a line each): their
     *  saved pictures read on a thread of their own, then shown as one snapshot on the UI thread, unless a newer answer
     *  was asked for meanwhile (UI thread). */
    private void slots(String answer) {
        final int ticket = ++slotsAsked;
        new Thread(() -> {
            String[] l = answer.split("\n", -1);
            long print;
            try { print = Long.parseUnsignedLong(l[0]); }
            catch (RuntimeException e) { android.util.Log.w(TAG, "lower display: slots without their fingerprint", e); return; }
            Bitmap[] pics = new Bitmap[SLOTS];
            boolean[] filled = new boolean[SLOTS];
            for (int i = 0; i < SLOTS && i + 1 < l.length; i++) {
                String line = l[i + 1];
                filled[i] = !line.isEmpty();
                if (!filled[i] || "-".equals(line)) continue;
                try { pics[i] = android.graphics.BitmapFactory.decodeFile(line); }
                catch (RuntimeException | OutOfMemoryError e) { android.util.Log.w(TAG, "lower display: slot " + (i + 1) + "'s picture", e); }
            }
            Slots made = new Slots(print, filled, pics);
            activity.runOnUiThread(() -> {
                if (ticket != slotsAsked) return;
                slotsShown = made;
                redraw();
            });
        }, "lower-slots").start();
    }

    /** The player is in front (onStart): the Presentation on the second display, in DS or one-screen mode. */
    void start() {
        // Both modes follow the displays: a lower screen that goes or comes back during a game closes or reopens its window.
        if (displays != null && !listening) {
            displays.registerDisplayListener(this, new android.os.Handler(android.os.Looper.getMainLooper()));
            listening = true;
        }
        if (ds) {
            reportDs(true);
        } else {
            syncWindow(lowerDisplayId, false);
        }
    }

    /** The player went to the background or ends (onStop): the display is Android's again, or the view's deck. */
    void stop() {
        if (listening && displays != null) {
            displays.unregisterDisplayListener(this);
            listening = false;
        }
        dismiss("the game is not in front");
    }

    @Override public void onDisplayAdded(int id) { displaysChanged(); }
    @Override public void onDisplayChanged(int id) { displaysChanged(); }
    @Override public void onDisplayRemoved(int id) {
        if (window != null && window.getDisplay().getDisplayId() == id) dismiss("its display went");
        displaysChanged();
    }

    /** A display came, changed or went: the DS split asks the native side again; one-screen mode reopens its window on
     *  the lower display when that is there (again), and stays closed while it isn't. */
    private void displaysChanged() {
        if (ds) {
            reportDs(false);
        } else if (displays != null && displays.getDisplay(lowerDisplayId) != null) {
            syncWindow(lowerDisplayId, false);
        }
    }

    /** The display table as `SecondDisplay` sends it (`second_display::parse`); sent when it changed, or always. */
    private void reportDs(boolean always) {
        if (displays == null) return;
        StringBuilder table = new StringBuilder();
        for (Display d : displays.getDisplays()) {
            android.graphics.Point size = new android.graphics.Point();
            d.getRealSize(size);
            String name = String.valueOf(d.getName()).replace('\t', ' ').replace('\n', ' ');
            android.util.DisplayMetrics m = new android.util.DisplayMetrics();
            d.getRealMetrics(m);
            table.append(d.getDisplayId()).append('\t').append(name).append('\t').append(size.x).append('\t').append(size.y)
                .append('\t').append(d.getFlags()).append('\t').append(typeOf(d)).append('\t').append(d.getState())
                .append('\t').append(m.xdpi).append('\t').append(m.ydpi).append('\t').append(m.densityDpi).append('\n');
        }
        int own = SecondDisplay.ownDisplayId(activity);
        if (window != null && !DisplayGuard.canPresentOn(own, window.getDisplay().getDisplayId())) {
            dismiss("the player moved onto the second display");
        }
        String t = table.toString();
        if (!always && t.equals(lastTable) && own == lastOwnDisplay) return;
        lastTable = t;
        lastOwnDisplay = own;
        int dsId;
        try { dsId = nativeDsDisplays(t, android.os.Build.MANUFACTURER, android.os.Build.MODEL, prop(FORCE_PROP), settings, own); }
        catch (Throwable e) { android.util.Log.w(TAG, "player ds split: displays not reported", e); return; }
        if (dsId >= 0) {
            syncWindow(dsId, true);
        } else if (lowerDisplayId >= 0 && !mode.isEmpty()) {
            // Lower screen Off on a built-in lower panel: no DS split, keep the lower panel black.
            syncWindow(lowerDisplayId, false);
        } else {
            dismiss("no second display for the split");
        }
    }

    /** Ensures at most one Presentation is shown, on `targetId` and with or without a DS EGL SurfaceView. */
    private void syncWindow(int targetId, boolean dsSurface) {
        if (targetId < 0) {
            dismiss("no second display");
            return;
        }
        int own = SecondDisplay.ownDisplayId(activity);
        if (!DisplayGuard.canPresentOn(own, targetId)) {
            android.util.Log.w(TAG, "lower display: refusing to open Presentation on player's own display " + targetId);
            dismiss("same display as the player");
            if (dsSurface) nativeDsFailed();
            return;
        }
        if (window != null && window.getDisplay().getDisplayId() == targetId && window.isShowing() && window.hasDsSurface == dsSurface) {
            return;
        }
        dismiss("switching display or mode");
        Display d = displays == null ? null : displays.getDisplay(targetId);
        if (d == null) {
            android.util.Log.i(TAG, "lower display: display " + targetId + " is gone");
            if (dsSurface) nativeDsFailed();
            return;
        }
        Window made = new Window(activity, d, dsSurface);
        // Android ends a Presentation by itself (its display went or changed size): the window is forgotten, so the next
        // display event can open a new one, and a DS surface lets go as with any other end.
        made.setOnDismissListener(x -> {
            made.closeCompanion();
            if (window != made) return;
            window = null;
            if (made.hasDsSurface) {
                made.surfaceGone();
                android.util.Log.i(TAG, "player ds split: the other screen went (Android closed it)");
            }
        });
        try {
            made.show();
            window = made;
            android.util.Log.i(TAG, dsSurface
                ? "player ds split: the other screen on display " + targetId
                : "lower display: on display " + targetId + " (" + mode + ")");
        } catch (RuntimeException e) { // WindowManager.InvalidDisplayException, BadTokenException
            android.util.Log.w(TAG, dsSurface
                ? "player ds split: no window on display " + targetId + "; one screen"
                : "lower display: couldn't open on display " + targetId, e);
            made.closeCompanion();
            if (dsSurface) nativeDsFailed();
        }
    }

    private void dismiss(String why) {
        Window w = window;
        window = null;
        if (w == null) return;
        try { w.dismiss(); } catch (RuntimeException e) { android.util.Log.w(TAG, "lower display: dismiss", e); }
        w.closeCompanion();
        if (w.hasDsSurface) {
            w.surfaceGone();
            android.util.Log.i(TAG, "player ds split: the other screen went (" + why + ")");
        }
    }

    /** The player resumed or paused (Android's Home, a dialog, the power key pause it first). */
    void resumed(boolean on) {
        resumed = on;
        if (on) {
            top = true;
            if (listening && SecondDisplay.ownDisplayId(activity) != lastOwnDisplay) displaysChanged();
        }
    }
    private boolean resumed, top = true;
    /** When the pad's focus was taken back, the last 20 seconds' (as the view's second_display::reclaim). */
    private final java.util.ArrayDeque<Long> reclaims = new java.util.ArrayDeque<>();

    /** The game's window got or lost the pad's keys. Lost while it stays resumed: a window on another display took them
     *  (the lower display's own launcher, a maker's lower-screen app before this Presentation covered it). The game takes
     *  them back a moment later, at most three times in 20 seconds, so a device that moves the focus on purpose wins. */
    void topResumed(boolean on) {
        top = on;
        if (!on) activity.getWindow().getDecorView().postDelayed(this::focusCheck, 300);
    }

    private void focusCheck() {
        if (top || !resumed || window == null || activity.isFinishing()) return;
        long now = android.os.SystemClock.uptimeMillis();
        while (!reclaims.isEmpty() && now - reclaims.peekFirst() > 20000) reclaims.pollFirst();
        if (reclaims.size() >= 3) { android.util.Log.i(TAG, "lower display: another window keeps the pad's focus, left there"); return; }
        reclaims.addLast(now);
        try {
            android.app.ActivityManager am = activity.getSystemService(android.app.ActivityManager.class);
            if (am != null) am.moveTaskToFront(activity.getTaskId(), 0);
            android.util.Log.i(TAG, "lower display: the game took the pad's focus back");
        } catch (RuntimeException e) { // SecurityException without REORDER_TASKS
            android.util.Log.w(TAG, "lower display: focus not taken back", e);
        }
    }

    /** What to show now (`lower_deck::Shows::code`), the slots when they changed (`nativeLowerSlots`'s lines, else
     *  null), and whether the pause menu is open above (`lowerPaused`), UI thread. Single-screen companion modes keep
     *  the companion view visible during pause (Console desk dimmed/locked, Manual & notes readable) and Off stays pure
     *  black; split DS games fade in the dark Continue/Swap overlay over the dimmed DS surface. */
    void show(int code, String slotLines, boolean lowerPaused) {
        if (slotLines != null) slots(slotLines);
        Window w = window;
        // A split DS game's other screen owns the panel while playing: never the desk over it (the view hands it While
        // playing Off; this holds should a play code come anyway).
        if (ds && code >= PLAY_DECK) code = 0;
        if (code == shows && lowerPaused == paused) return;
        boolean wasHidden = shows == 0 || shows >= PLAY_DECK;
        shows = code;
        paused = lowerPaused;
        if (w == null) return;
        w.syncPlay();
        if (w.hasDsSurface) {
            if (code != 0 && base != null) {
                w.deck.animate().cancel();
                w.deck.setVisibility(View.VISIBLE);
                if (wasHidden) {
                    w.deck.setAlpha(0f);
                    w.deck.animate().alpha(1f).setDuration(140).start();
                } else {
                    w.deck.setAlpha(1f);
                }
                w.deck.invalidate();
            } else {
                w.deck.animate().cancel();
                w.deck.setAlpha(1f);
                w.deck.setVisibility(View.GONE);
            }
            return;
        }
        if (wasHidden && (code == 1 || code == 2)) {
            w.deck.setAlpha(0f);
            w.deck.animate().alpha(1f).setDuration(140).start();
        } else if (code == 0 || code >= PLAY_DECK) {
            w.deck.animate().cancel();
            w.deck.setAlpha(1f);
        }
        w.deck.invalidate();
    }

    /** The calm deck covers the split surface only during the core's initial blank frames. */
    private boolean opening = true;

    void gameVisible() {
        opening = false;
        redraw();
    }

    /** After a frame (GL thread): the companion deck has a new picture. It is read on a thread of its own and shown on
     *  the UI thread, only by the window it was asked for (a picture painted for an earlier window or display is let
     *  go); a later picture wins. */
    void companionChanged() {
        final Window asked = window;
        if (asked == null) return;
        try {
            companionReader.execute(() -> {
                int[] got;
                try { got = nativeCompanionPixels(); }
                catch (Throwable e) { android.util.Log.w(TAG, "lower display: companion picture", e); return; }
                if (got == null || got.length < 4) return;
                int w = got[0], h = got[1];
                long generation = ((long) got[2] << 32) | (got[3] & 0xffffffffL);
                if (w <= 0 || h <= 0 || got.length != 4 + w * h) return;
                Bitmap made;
                try { made = Bitmap.createBitmap(got, 4, w, w, h, Bitmap.Config.ARGB_8888); }
                catch (RuntimeException | OutOfMemoryError e) { android.util.Log.w(TAG, "lower display: companion picture", e); return; }
                activity.runOnUiThread(() -> {
                    Window win = window;
                    LowerManualView c = win == null || win != asked ? null : win.companion;
                    if (c == null) { made.recycle(); return; }
                    c.setCompanionPicture(made, generation);
                });
            });
        } catch (java.util.concurrent.RejectedExecutionException gone) {
            // The player is ending.
        }
    }

    /** The game ends for good (the player's teardown): the display is let go and the picture reader stops; a picture
     *  still being read is dropped. UI thread. */
    void end() {
        stop();
        companionReader.shutdownNow();
    }

    private void redraw() {
        Window w = window;
        if (w == null) return;
        if (w.hasDsSurface) {
            boolean wantDeck = (opening || shows != 0) && base != null;
            w.deck.setVisibility(wantDeck ? View.VISIBLE : View.GONE);
            if (wantDeck) w.deck.setAlpha(1f);
        }
        w.syncPlay();
    }

    /** `Display.getType()`, as `SecondDisplay` reads it (-1 where Android doesn't let it be read). */
    private static int typeOf(Display d) {
        try { return (Integer) Display.class.getMethod("getType").invoke(d); }
        catch (Throwable e) { return -1; }
    }

    private static String prop(String name) {
        try { return String.valueOf(Class.forName("android.os.SystemProperties").getMethod("get", String.class).invoke(null, name)); }
        catch (Throwable e) { return ""; }
    }

    /** Where the picture goes in a view of `vw` x `vh`: whole, centred (it was painted at this display's size, so it
     *  fills it). */
    private static Rect fit(int w, int h, int vw, int vh) {
        float k = Math.min(vw / (float) w, vh / (float) h);
        int dw = Math.round(w * k), dh = Math.round(h * k);
        int x = (vw - dw) / 2, y = (vh - dh) / 2;
        return new Rect(x, y, x + dw, y + dh);
    }

    /** The Presentation: black behind, never focusable, no system bars. Holds the DS SurfaceView (when split) underneath
     *  the Deck overlay view so playing shows the 60 Hz DS surface (Deck GONE) and pausing shows the pre-rendered deck
     *  (Deck VISIBLE) inside one single Presentation on Display 1. */
    private final class Window extends android.app.Presentation implements SurfaceHolder.Callback, View.OnTouchListener {
        final boolean hasDsSurface;
        final Deck deck;
        /** While playing a one-screen game: the companion over the deck (made once the desk's picture is read), the desk
         *  picture it was given and the `shows` code it last started for (0: none). UI thread. */
        private LowerManualView companion;
        private Bitmap companionDesk;
        private int companionStart;
        private FrameLayout root;
        /** The DS surface's generation (nativeDsSurface), 0 while there is none. UI thread. */
        private long surfaceGen;

        Window(Activity outer, Display display, boolean hasDsSurface) {
            super(outer, display);
            this.hasDsSurface = hasDsSurface;
            int flags = WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE | WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN;
            if (hasDsSurface) flags |= WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON;
            getWindow().addFlags(flags);
            getWindow().setBackgroundDrawable(new android.graphics.drawable.ColorDrawable(Color.BLACK));
            setCancelable(false);
            deck = new Deck(getContext());
            // Over the split DS screen the deck lets it show through, dimmed (Deck.onDraw).
            if (hasDsSurface) deck.setBackgroundColor(Color.TRANSPARENT);
        }

        @Override protected void onCreate(android.os.Bundle saved) {
            super.onCreate(saved);
            FrameLayout root = new FrameLayout(getContext());
            this.root = root;
            root.setBackgroundColor(Color.BLACK);
            root.setFocusable(false);
            if (hasDsSurface) {
                SurfaceView dsView = new SurfaceView(getContext());
                dsView.getHolder().addCallback(this);
                dsView.setOnTouchListener(this);
                root.addView(dsView, new FrameLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
                deck.setVisibility((opening || shows != 0) && base != null ? View.VISIBLE : View.GONE);
            }
            root.addView(deck, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
            setContentView(root);
            syncPlay();
            if (android.os.Build.VERSION.SDK_INT >= 30) {
                android.view.WindowInsetsController c = getWindow().getInsetsController();
                if (c != null) {
                    c.hide(android.view.WindowInsets.Type.systemBars());
                    c.setSystemBarsBehavior(android.view.WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                }
            } else {
                root.setSystemUiVisibility(View.SYSTEM_UI_FLAG_FULLSCREEN | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                    | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY | View.SYSTEM_UI_FLAG_LAYOUT_STABLE);
            }
        }

        /** While playing a one-screen game the companion lies over the deck; under the pause (and for 0) it hides and
         *  keeps its tab, page and zoom for Continue. The pause's deck is drawn by `Deck` as before. UI thread. */
        void syncPlay() {
            if (root == null) return;
            boolean play = !hasDsSurface && shows >= PLAY_DECK;
            if (play && companion == null && !deckPending) {
                companion = makeCompanion(getContext());
                root.addView(companion, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
            }
            LowerManualView c = companion;
            if (c != null) {
                // The desk picture as it is now: given again should it come (or change) after the companion was made. The
                // playing desk (the table, no card) where the file has one, else the calm paused deck.
                Bitmap desk = playDesk != null ? playDesk : base;
                if (desk != companionDesk) {
                    companionDesk = desk;
                    c.setDeskBitmap(desk, null);
                }
                if (play && companionStart != shows) {
                    companionStart = shows;
                    c.startOnDesk(shows == PLAY_DECK);
                }
                if (play && c.getVisibility() != View.VISIBLE) {
                    c.setVisibility(View.VISIBLE);
                    c.onShown();
                } else if (!play) {
                    c.setVisibility(View.GONE);
                }
                c.setPaused(paused);
            }
            deck.invalidate();
        }

        /** The window goes: the companion's PDF, file, worker thread and pictures are let go. Once; UI thread. */
        void closeCompanion() {
            LowerManualView c = companion;
            companion = null;
            companionDesk = null;
            companionStart = 0;
            if (c == null) return;
            c.close();
            if (root != null) root.removeView(c);
            gl.accept(PlayerSecond::nativeCompanionClose);
        }

        @Override public void surfaceCreated(SurfaceHolder holder) {
            // The DS runs at 60: the panel below may run at 60 Hz for it (the Duo's 120 Hz panel saves power).
            if (android.os.Build.VERSION.SDK_INT >= 30) {
                try { holder.getSurface().setFrameRate(60f, android.view.Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE); }
                catch (RuntimeException e) { android.util.Log.w(TAG, "player ds split: no 60 Hz vote", e); }
            }
        }
        @Override public void surfaceChanged(SurfaceHolder holder, int format, int w, int h) {
            try { surfaceGen = nativeDsSurface(holder.getSurface(), w, h); } catch (Throwable e) { android.util.Log.w(TAG, "player ds split: surface", e); }
            gl.accept(() -> {});
        }
        @Override public void surfaceDestroyed(SurfaceHolder holder) { surfaceGone(); }

        /** The DS surface goes (destroyed, or the window dismissed): returns once a frame being drawn into it has ended,
         *  nothing is drawn into it afterwards. Then, on the GL thread, a stylus it held lets go and a frame comes (also
         *  under the pause), so the main display shows both DS screens until a surface is back. */
        void surfaceGone() {
            final long gen = surfaceGen;
            surfaceGen = 0;
            if (gen == 0) return;
            try { nativeDsSurfaceGone(gen); } catch (Throwable e) { android.util.Log.w(TAG, "player ds split: surface gone", e); }
            gl.accept(() -> nativeDsTouch(gen, -1, 0, 0, 3));
        }

        @Override public boolean onTouch(View v, MotionEvent event) {
            final long gen = surfaceGen;
            int action = event.getActionMasked();
            if (action == MotionEvent.ACTION_CANCEL) {
                gl.accept(() -> nativeDsTouch(gen, -1, 0, 0, 3));
            } else if (action == MotionEvent.ACTION_MOVE) {
                for (int i = 0; i < event.getPointerCount(); i++) {
                    final int id = event.getPointerId(i);
                    final float x = event.getX(i), y = event.getY(i);
                    gl.accept(() -> nativeDsTouch(gen, id, x, y, 1));
                }
            } else {
                int i = event.getActionIndex();
                final int id = event.getPointerId(i);
                final float x = event.getX(i), y = event.getY(i);
                final int phase = (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_POINTER_UP) ? 2 : 0;
                gl.accept(() -> nativeDsTouch(gen, id, x, y, phase));
            }
            return true;
        }
    }

    /** While playing a one-screen game: the game's reading companion, never focusable. Its own desk is the paused deck's
     *  calm picture (made after it is read, so Console desk opens on it); without that picture there is no desk to go to. */
    private LowerManualView makeCompanion(android.content.Context context) {
        LowerManualView v = new LowerManualView(context, reading[R_TITLE], reading[R_MANUAL], reading[R_BOX], reading[R_NOTE], bg, fg, accent, null);
        v.setLabels(labels);
        v.setGameExtras(reading[R_CONTROLS], reading[R_INFO]);
        v.setAchievementsText(reading[R_ACHIEVEMENTS]);
        v.setMapPaths(LowerManualPager.splitPaths(reading[R_MAPS], reading[R_MAP]));
        v.setGuideFiles(LowerManualPager.splitPaths(reading[R_GUIDE_FILES], ""));
        final String gameKey = reading[R_GAME_KEY];
        v.setBookmark(reading[R_BOOKMARK], gameKey.isEmpty() ? null : json -> {
            try {
                nativeSaveGuideBookmark(gameKey, json);
            } catch (Throwable e) {
                android.util.Log.w(TAG, "lower display: guide bookmark not saved", e);
            }
        });
        final android.util.DisplayMetrics m = context.getResources().getDisplayMetrics();
        v.setCompanionDeck(new LowerManualView.CompanionDeck() {
            @Override public void place(int w, int h, int readingTab) {
                gl.accept(() -> nativeCompanionOpen(w, h, m.xdpi, m.ydpi, m.densityDpi, readingTab));
            }
            @Override public void tap(long generation, float x, float y) {
                gl.accept(() -> {
                    int answer = nativeCompanionTap(generation, x, y);
                    if (answer == 0) return;
                    activity.runOnUiThread(() -> {
                        Window win = window;
                        if (win != null && win.companion == v) v.companionAnswer(answer);
                    });
                });
            }
        });
        return v;
    }

    /** Black, or the paused deck (and its pill). A lift that wasn't a drag goes to Rust as a tap. */
    private final class Deck extends View {
        private float downX, downY;
        private final Rect src = new Rect();

        Deck(android.content.Context context) {
            super(context);
            setBackgroundColor(Color.BLACK);
            setFocusable(false);
        }

        @Override protected void onDraw(Canvas c) {
            Bitmap b = base;
            // While playing or paused in a companion mode: black under the companion (and until it comes).
            if (shows >= PLAY_DECK) return;
            Window w = window;
            boolean split = w != null && w.hasDsSurface;
            // Only split DS games cover their initial blank EGL frames with the dark base deck; one-screen Off stays
            // pure OLED black from frame 0 through pause.
            if ((!(split && opening) && shows == 0) || b == null) return;
            Rect to = fit(b.getWidth(), b.getHeight(), getWidth(), getHeight());
            float k = to.width() / (float) b.getWidth();
            // Over the split DS screen: that screen dimmed, the deck's controls over it (the calm deck's console would
            // hide where the game stands). Else the whole deck.
            if (split && !opening) {
                c.drawColor(Color.argb(DIM, 0, 0, 0));
            } else {
                src.set(0, 0, b.getWidth(), b.getHeight());
                c.drawBitmap(b, src, to, null);
            }
            if (shows != 2) return;
            part(c, patch, patchAt, to, k);
            if (split) part(c, swapPatch, swapAt, to, k);
            Rect[] pics = slotPics;
            Slots shown = slotsShown;
            if (pics == null || shown == null) return;
            Bitmap[] bitmaps = shown.pictures;
            Rect[] labelRects = filledLabelAt;
            Bitmap[] labelParts = filledLabels;
            for (int i = 0; i < SLOTS; i++) {
                if (!shown.filled[i]) continue;
                if (labelRects != null && labelParts != null) {
                    part(c, labelParts[i], labelRects[i], to, k);
                }
                Rect at = scaled(pics[i], to, k);
                paint.setColor(Color.BLACK);
                c.drawRect(at, paint);
                Bitmap p = bitmaps[i];
                if (p == null) continue;
                // Whole, in the game's shape, centred in the slot's place.
                float s = Math.min(at.width() / (float) p.getWidth(), at.height() / (float) p.getHeight());
                int dw = Math.round(p.getWidth() * s), dh = Math.round(p.getHeight() * s);
                dst.set(at.centerX() - dw / 2, at.centerY() - dh / 2, at.centerX() - dw / 2 + dw, at.centerY() - dh / 2 + dh);
                src.set(0, 0, p.getWidth(), p.getHeight());
                c.drawBitmap(p, src, dst, smooth);
            }
        }

        private final android.graphics.Paint paint = new android.graphics.Paint();
        private final android.graphics.Paint smooth = new android.graphics.Paint(android.graphics.Paint.FILTER_BITMAP_FLAG);
        private final Rect dst = new Rect();

        /** A patch of the deck at its place in the shown picture. */
        private void part(Canvas c, Bitmap p, Rect at, Rect to, float k) {
            if (p == null || at == null) return;
            src.set(0, 0, p.getWidth(), p.getHeight());
            c.drawBitmap(p, src, scaled(at, to, k), null);
        }

        private Rect scaled(Rect at, Rect to, float k) {
            return new Rect(to.left + Math.round(at.left * k), to.top + Math.round(at.top * k), to.left + Math.round(at.right * k), to.top + Math.round(at.bottom * k));
        }

        @Override public boolean onTouchEvent(MotionEvent e) {
            int action = e.getActionMasked();
            if (action == MotionEvent.ACTION_DOWN) { downX = e.getX(); downY = e.getY(); return true; }
            if (action != MotionEvent.ACTION_UP) return true;
            float slop = android.view.ViewConfiguration.get(getContext()).getScaledTouchSlop();
            if (Math.abs(e.getX() - downX) > slop * 2 || Math.abs(e.getY() - downY) > slop * 2) return true;
            // While playing: the companion's taps, never the game's (no pause, Continue or slot from here).
            if (shows >= PLAY_DECK) return true;
            Bitmap b = base;
            if (b == null || shows != 2) return true;
            Rect to = fit(b.getWidth(), b.getHeight(), getWidth(), getHeight());
            // The slots this tap saw (none yet: a slot tap does nothing until they show).
            Slots shown = slotsShown;
            taps.tap((e.getX() - to.left) / Math.max(1, to.width()), (e.getY() - to.top) / Math.max(1, to.height()), shown == null ? 0 : shown.print);
            return true;
        }
    }
}
