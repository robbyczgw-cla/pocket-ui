package xyz.pocketui.app;

import java.util.concurrent.atomic.AtomicLong;

/**
 * Pocket Media's one owner while something plays: what is wanted, the sound's focus, the place, and what comes next. It lives
 * in the {@code :media} process on that process's main thread, knows no Activity and waits for nothing: whatever can block (a
 * player, the card, the library's process) is asked through the interfaces below and answers by calling back here.
 *
 * <p>There is one place that starts the sound ({@link #pump}). It needs the player's wish, a prepared title, the focus, the
 * view in front and no jump under way; every reason that ends one of these takes the permit back that {@code start} carries.
 * No Android classes: tested on the JVM (MediaCoreTest).
 */
final class MediaCore {
    /** Phases as the page and the library read them, in the order of {@code desk::Phase}. */
    static final int OPENING = 0, BUFFERING = 1, PLAYING = 2, PAUSED = 3, OVER = 4, BROKEN = 5;
    /** Why a place is saved, in the order of {@code journal::Why}. */
    static final int TICK = 0, PAUSE = 1, SEEK = 2, SWITCH = 3, SLEEP = 4, END = 5;
    /** What a key means: {@code {op, argument}}. */
    static final int NOTHING = 0, PLAY = 1, STOP = 2, SEEK_TO = 3, SEEK_BY = 4, AUDIO = 5, TEXT = 6, GO = 7, QUIT = 8;
    /** What the page says for a while. */
    static final int NO_NOTE = 0, SLOW = 1, NO_JUMPS = 2, NO_SOUND = 3, NO_PICTURE = 4;

    /** The number of the subtitles that lie beside the film. The page reads those, no player does. */
    static final int BESIDE = 1000;

    static final long PREPARE_MS = 15_000, PAUSE_MS = 1_500, ANSWER_MS = 5_000, FRAME_MS = 1_500, PART_MS = 20_000;
    static final long STILL_MS = 500, FINISH_MS = 5_000, SAVE_EVERY_MS = 10_000, SLOW_MS = 2_500, RIGHT_MS = 2_000;
    /** So long the device is up before something goes on by itself: headphones that went away are noticed in this time. */
    static final long UP_MS = 1_500;
    /** So long after waking the wish to go on lasts; then nothing starts by itself. */
    static final long LAPSES_MS = 10_000;

    /** A title to play. It owns its files until {@link #close}. */
    static class Part {
        final long item, atMs;
        final int index;
        final boolean video;
        /** The library's own words for the page and the journal. */
        final String about;
        Part(long item, int index, boolean video, long atMs, String about) {
            this.item = item; this.index = index; this.video = video; this.atMs = atMs; this.about = about;
        }
        void close() {}
    }

    /** One title's decoder. Everything returns at once; answers carry the number it was made with. */
    interface Player {
        void prepare();
        void start(long permit);
        void pause();
        void seek(long ms);
        void surface();
        void volume(float of);
        /** Subtitles inside the file; -1: none. */
        void text(int track);
        void release();
    }
    interface Players {
        /** Null: too many are still ending. {@code audio} -1: the file's own choice. */
        Player make(int pg, Part part, int audio, AtomicLong permits);
    }
    interface Focus {
        int NO = 0, HELD = 1, LATER = 2;
        int ask();
        void drop();
    }
    interface Screen {
        /** A new surface for this player. */
        void open(int pg);
        void prepared(int pg);
        void drop(int pg);
        /** Keeps the picture as the title's own; answered with {@link #stilled}. */
        void still();
        void redraw();
    }
    interface Page {
        void take(Part part);
        void state(int phase, long posMs, long atNs, long durMs, int audio, int sub);
        /** The title's tracks; answers with what to change for the player's own choice. */
        long[] tracks(String lines, int audio);
        void words(String shown);
        void note(int what);
        long[] ended();
        /** Time passed while the title is over: the count to the next one. */
        long[] tick(long ms);
        /** Set by the player: what plays goes on by itself after sleep. */
        boolean resumes();
    }
    interface Journal {
        void store(long item, long posMs, long durMs, int why);
        /** Answers {@link #finished} when nothing is written any more. */
        void finish();
    }
    interface Library {
        void tell(String what);
        void part(long n, int index);
    }
    interface House {
        long ms();
        long nanos();
        /** Playing is over and saved: the view goes. */
        void left();
        /** Something of the system's player hangs: this process ends itself, and only this one. */
        void end();
        void awake(boolean on);
        /** Asks whether the title's folder may still be read: an open file reads on without that. A no is told to {@link #denied}. */
        void mayRead(Part part);
        /** False from the moment the screen goes off. */
        boolean screenOn();
        /** Every output there is, by kind and name: equal as long as the sound has nowhere else to go. */
        String outputs();
    }

    private enum Stage { EMPTY, PREPARING, READY, ENDED }
    private enum Ear { NONE, LATER, HELD, AWAY }
    /** The player there is, on its way out: silent first, then gone. Nothing new is made before both are certain. */
    private enum Leaving { NO, PAUSING, RELEASING }
    private enum Closing { NO, PAUSING, STILL, RELEASING, FINISHING, DONE }

    private final Players players;
    private final Focus focus;
    private final Screen screen;
    private final Page page;
    private final Journal journal;
    private final Library library;
    private final House house;

    private final AtomicLong permits = new AtomicLong();
    private final MediaSurface.Settle settle = new MediaSurface.Settle(ANSWER_MS, FRAME_MS);
    private Stage stage = Stage.EMPTY;
    private Ear ear = Ear.NONE;
    private Closing closing = Closing.NO;
    private Leaving leaving = Leaving.NO;
    private Runnable then;
    /** What plays, and the next title while the player of this one is still leaving. */
    private Part part, came;
    private Player player;
    private int pg, audio = -1, sub = -1;
    /** The sound is wanted; only a person says so again after anything but a short interruption. */
    private boolean want, front = true, started, playing, quiet;
    private boolean opening, rebuilt, known, slow, stopping, stuck, waits;
    /** The film has no picture on the screen: no sound either, until there is one again. */
    private boolean blank;
    /** Where it is, and where it surely was: a wish isn't a place before it was reached. */
    private long pos, posNs, sure, dur = -1, target;
    private long by, stopBy, savedAt, tickedAt, asked, rightAt;
    private int why = PAUSE;
    /** A sound of this visit has started; before that sleep has nothing to go on with. */
    private boolean ran;
    /** It played as the device went to sleep, and goes on after it unless anything else stops it; on the outputs of then. */
    private boolean again;
    private String heardOn;
    /** When the device woke up; negative: it isn't up. */
    private long upAt = -1;

    MediaCore(Players players, Focus focus, Screen screen, Page page, Journal journal, Library library, House house) {
        this.players = players; this.focus = focus; this.screen = screen; this.page = page;
        this.journal = journal; this.library = library; this.house = house;
        tickedAt = house.ms();
    }

    // ---- titles ----

    /** The first title: a person just chose it. */
    void begin(Part first) {
        want = true;
        open(first);
        listen();
        pump();
    }

    /** The library's answer to {@link Library#part}. One that comes too late is only closed. */
    void part(long n, Part next, String fault) {
        if (closing != Closing.NO || n != asked || !waits) {
            if (next != null) next.close();
            return;
        }
        waits = false;
        if (next == null) { broken(fault); return; }
        came = next;
        if (leaving == Leaving.NO) arrived();
    }
    private void arrived() {
        if (came == null) return;
        Part next = came;
        came = null;
        open(next);
        pump();
    }

    private void open(Part next) {
        if (part != null && part != next) part.close();
        part = next;
        known = rebuilt = blank = false;
        audio = sub = -1;
        sure = next.atMs;
        page.take(next);
        page.note(NO_NOTE);
        make(next.atMs);
    }

    private void make(long at) {
        pg++;
        pos = at; posNs = house.nanos(); target = at;
        settle.reset();
        if (part.video) screen.open(pg);
        player = players.make(pg, part, audio, permits);
        if (player == null) { broken("Busy"); return; }
        stage = Stage.PREPARING;
        by = house.ms() + PREPARE_MS;
        player.prepare();
        report();
    }

    /**
     * The player goes, and only then {@code next} happens. One that may be heard has to be silent first; one that answers
     * neither time keeps its sound for good, and then this process ends. Its files stay the title's.
     */
    private void letGo(Runnable next) {
        permits.incrementAndGet();
        boolean heard = started || stopping, paused = stopping;
        started = playing = stopping = false;
        settle.forget();
        stage = Stage.EMPTY;
        then = next;
        if (leaving != Leaving.NO) return;
        if (player == null) { gone(); return; }
        if (!heard) { release(); return; }
        leaving = Leaving.PAUSING;
        if (!paused) { stopBy = house.ms() + PAUSE_MS; player.pause(); }
    }
    private void release() {
        leaving = Leaving.RELEASING;
        stopBy = house.ms() + PAUSE_MS;
        player.release();
    }
    void released(int from) {
        if (from != pg || leaving != Leaving.RELEASING) return;
        player = null;
        if (part != null && part.video) screen.drop(pg);
        gone();
    }
    private void gone() {
        leaving = Leaving.NO;
        Runnable next = then;
        then = null;
        if (next != null) next.run();
    }
    /** Whether a word of this player still counts: of the one that plays, and not of one that is leaving. */
    private boolean hears(int from) { return from == pg && player != null && leaving == Leaving.NO; }

    private void go(int index) {
        if (stage != Stage.ENDED) save(SWITCH);
        if (came != null) { came.close(); came = null; }
        known = false;
        page.words("");
        by = house.ms() + PART_MS;
        waits = true;
        library.part(++asked, index);
        letGo(this::arrived);
        report();
    }

    // ---- what a person or the system wants ----

    void act(long[] op) {
        if (op == null || op.length < 2 || closing != Closing.NO) return;
        switch ((int) op[0]) {
            case PLAY: play(); break;
            case STOP: stop(PAUSE); break;
            case SEEK_TO: seek(op[1]); break;
            case SEEK_BY: seek((settle.open() ? settle.target() : now()) + op[1]); break;
            case AUDIO: audio((int) op[1]); break;
            case TEXT: text((int) op[1]); break;
            case GO: want = true; if (ear != Ear.HELD) listen(); go((int) op[1]); break;
            case QUIT: quit(); break;
            default:
        }
        screen.redraw();
    }

    /** What the page wants without anyone having pressed a key: another title comes as silent or as loud as this one was. */
    private void byItself(long[] op) {
        if (op != null && op.length > 1 && op[0] == GO && closing == Closing.NO) { go((int) op[1]); screen.redraw(); }
        else act(op);
    }

    void play() {
        again = false;
        if (closing != Closing.NO || !front) return;
        want = true;
        if (ear != Ear.HELD) listen();
        if (stage == Stage.ENDED && want) seek(0); else if (blank && stage == Stage.READY && !settle.open()) jump(sure); else pump();
        report();
    }

    /** The screen goes off: the lid, the power key, its timeout. */
    void screenOff() {
        doze();
        stop(SLEEP);
    }

    /** Before sleep stops the sound: whether to go on after it. */
    private void doze() {
        if (closing != Closing.NO || !ran || !want || ear != Ear.HELD || stage == Stage.ENDED || !page.resumes()) return;
        again = true;
        heardOn = house.outputs();
    }

    /** Pauses until a person asks for more: a key, headphones gone, another app; also the lid and the screen off, unless set otherwise. */
    void stop(int because) {
        if (because != SLEEP) again = false;
        want = false;
        if (ear == Ear.LATER) { focus.drop(); ear = Ear.NONE; }
        halt(because);
    }

    /** The view left the front, or came back. Coming back starts nothing, except after sleep where that is set ({@link #tick}). */
    void front(boolean on) {
        front = on;
        if (on) { rightAt = house.ms() - RIGHT_MS; screen.redraw(); }
        if (on || closing != Closing.NO) return;
        // With the screen still on someone went elsewhere, which is no sleep.
        if (house.screenOn()) again = false; else doze();
        stop(SLEEP);
        if (ear != Ear.NONE) { focus.drop(); ear = Ear.NONE; }
    }

    private void halt(int because) {
        why = because;
        boolean ran = started;
        pump();
        if (!ran) save(because);
        report();
    }

    private void listen() {
        int got = focus.ask();
        ear = got == Focus.HELD ? Ear.HELD : got == Focus.LATER ? Ear.LATER : Ear.NONE;
        if (ear == Ear.HELD) loud(true);
        if (ear == Ear.NONE) { want = false; page.note(NO_SOUND); library.tell("audiolost|" + item()); }
    }

    /** Someone else needs the sound for a moment. It goes on by itself when nothing else ended the wish meanwhile. */
    void focusAway() {
        if (ear != Ear.HELD) return;
        ear = Ear.AWAY;
        halt(PAUSE);
    }

    void focusBack() {
        if (ear == Ear.NONE) return;
        ear = Ear.HELD;
        loud(true);
        pump();
        report();
    }

    void focusGone() {
        if (ear == Ear.NONE) return;
        focus.drop();
        ear = Ear.NONE;
        stop(PAUSE);
    }

    void focusDuck() { if (ear == Ear.HELD) loud(false); }

    private void loud(boolean full) {
        if (quiet != full) return;
        quiet = !full;
        if (player != null) player.volume(full ? 1f : .2f);
    }

    private void seek(long to) {
        if (stage != Stage.READY && stage != Stage.ENDED) return;
        if (stage == Stage.ENDED) stage = Stage.READY;
        jump(Math.max(0, dur > 0 ? Math.min(to, dur) : to));
    }

    private void jump(long to) {
        target = to;
        long send = settle.ask(to, part.video, house.ms());
        pump();
        if (send >= 0) player.seek(send);
        report();
    }

    /** Another sound track is a new player at the same place. */
    private void audio(int track) {
        if (stage != Stage.READY && stage != Stage.ENDED || track == audio) return;
        audio = track;
        again();
    }

    private void text(int track) {
        sub = track;
        page.words("");
        if (player != null && stage != Stage.PREPARING) player.text(inside());
        report();
    }

    private int inside() { return sub == BESIDE ? -1 : sub; }

    private void again() {
        long at = settle.open() ? settle.target() : stage == Stage.PREPARING ? target : now();
        pos = at;
        posNs = house.nanos();
        letGo(() -> { make(at); pump(); });
        report();
    }

    /** The one place where the sound starts, and where it stops. */
    private void pump() {
        boolean may = want && front && stage == Stage.READY && ear == Ear.HELD && !settle.open() && !(part.video && blank) && closing == Closing.NO;
        if (may && !started) {
            started = true;
            stopping = false;
            player.start(permits.incrementAndGet());
        } else if (!may && started) {
            permits.incrementAndGet();
            started = false;
            stopping = true;
            stopBy = house.ms() + PAUSE_MS;
            player.pause();
        }
        house.awake(may);
    }

    // ---- the player's answers ----

    void prepared(int from, long length, String tracks, int chosen) {
        if (!hears(from) || stage != Stage.PREPARING || closing != Closing.NO) return;
        stage = Stage.READY;
        dur = length > 0 ? length : -1;
        audio = chosen;
        if (part.video) screen.prepared(pg);
        if (quiet) player.volume(.2f);
        if (inside() >= 0) player.text(sub);
        boolean first = !known;
        library.tell("ready|" + item());
        library.tell("tracks|" + item() + "|" + tracks);
        long[] choice = page.tracks(tracks, chosen);
        long at = dur > 0 && target >= dur ? 0 : target;
        opening = true;
        if (!known) sure = at;
        known = true;
        pos = at;
        if (first && choice != null && choice[0] == AUDIO && choice[1] != chosen) { target = at; audio((int) choice[1]); return; }
        // Subtitles are chosen again each time: a player made anew for another sound track knows nothing of them.
        if (choice != null && choice[0] == TEXT) text((int) choice[1]);
        // A film's first picture comes with a jump, also to its start: only then is there something to look at while paused.
        if (part.video || at > 0) jump(at); else opening = false;
        pump();
        report();
    }

    void started(int from, long ms, long ns) {
        if (!hears(from) || !started) return;
        playing = ran = true;
        savedAt = house.ms();
        place(ms, ns);
        report();
    }

    void position(int from, long ms, long ns) {
        if (!hears(from) || !playing || settle.open()) return;
        place(ms, ns);
        report();
    }

    void paused(int from, long ms, long ns) {
        if (from == pg && leaving == Leaving.PAUSING) { release(); return; }
        if (!hears(from) || started) return;
        stopping = playing = false;
        boolean jumps = settle.open();
        if (!jumps && stage == Stage.READY) place(ms, ns);
        if (closing == Closing.PAUSING) { still(); return; }
        if (closing != Closing.NO || jumps) return;
        save(why);
        if (part.video) screen.still();
        report();
    }

    void seeking(int from) { if (hears(from)) settle.began(); }
    /** The jump the pictures arriving now belong to. */
    int turn() { return settle.turn(); }

    void sought(int from, long ms, long ns) {
        if (!hears(from)) return;
        if (settle.owes()) {
            // The answer to a jump given up: it says nothing of the one that came after it, which goes out only now.
            long held = settle.answered(house.ms());
            if (held >= 0) player.seek(held);
            return;
        }
        if (!settle.open()) return;
        long next = settle.answered(house.ms());
        pos = Math.max(0, ms); posNs = ns;
        if (next >= 0) player.seek(next); else landed();
    }

    /** A picture is on the screen, taken over and drawn; it came during the jump {@code turn}. */
    void frame(int from, int turn) {
        if (!hears(from)) return;
        settle.frame(turn);
        landed();
    }

    /** The screen lost its surface and has another one: what was asked of the old one is asked again. */
    void surface(int from) {
        if (!hears(from) || stage == Stage.PREPARING) return;
        player.surface();
        if (stage != Stage.READY) return;
        if (!settle.open()) { jump(now()); return; }
        long send = settle.renewed(house.ms());
        if (send >= 0) player.seek(send);
    }

    private void landed() {
        if (closing != Closing.NO || !settle.take()) return;
        if (slow || blank) page.note(NO_NOTE);
        slow = blank = false;
        sure = pos;
        library.tell("settled|" + item() + "|" + pos);
        if (!opening && target > 15_000 && pos < 1_000) { page.note(NO_JUMPS); library.tell("nojumps|" + item()); }
        boolean first = opening;
        opening = false;
        if (!first) save(SEEK);
        pump();
        report();
    }

    void words(int from, String shown) { if (hears(from) && inside() >= 0) { page.words(shown); screen.redraw(); } }

    void silent(int from) {
        if (!hears(from) || closing != Closing.NO) return;
        page.note(NO_SOUND);
        library.tell("audiolost|" + item());
    }

    /** The title is over. After an error, or from a player that was let go, this is never heard. */
    void ended(int from) {
        // Told of the place before a jump, it says nothing about the one jumped to.
        if (!hears(from) || stage != Stage.READY || closing != Closing.NO || settle.open()) return;
        stage = Stage.ENDED;
        permits.incrementAndGet();
        started = playing = stopping = false;
        settle.forget();
        if (dur > 0) place(dur, house.nanos());
        save(END);
        library.tell("ended|" + item());
        report();
        byItself(page.ended());
    }

    /** An error: this player is silent, and answers nothing but its release. */
    void failed(int from, String fault) {
        if (from != pg || player == null || leaving == Leaving.RELEASING) return;
        started = playing = stopping = false;
        if (leaving == Leaving.PAUSING) { release(); return; }
        if (closing == Closing.PAUSING) { stage = Stage.EMPTY; still(); return; }
        stage = Stage.EMPTY;
        broken(fault);
    }

    /** The screen can't show this player's picture, one that came during the jump {@code turn}: the sound waits for one as well. */
    void blind(int from, int turn) {
        if (!hears(from) || !settle.own(turn)) return;
        blind();
    }
    private void blind() {
        if (part == null || closing != Closing.NO || !part.video || blank && !settle.open()) return;
        settle.forget();
        slow = opening = false;
        blank = true;
        pos = sure;
        page.note(NO_PICTURE);
        stop(PAUSE);
    }

    /** Android took the folder's right back: what is open could be read on, but the player no longer wants that. */
    void denied(Part of) { if (of == part) broken("Permission"); }

    private void broken(String fault) {
        if (closing != Closing.NO) return;
        library.tell("failed|" + item() + "|" + (fault == null ? "Playback" : fault));
        quit();
    }

    // ---- time ----

    /** A few times a second. */
    void tick() {
        long now = house.ms(), passed = now - tickedAt;
        tickedAt = now;
        if ((stopping || leaving != Leaving.NO) && now >= stopBy) { hang(); return; }
        if (closing != Closing.NO) { close(now); return; }
        if (!again || !house.screenOn()) upAt = -1;
        else if (upAt < 0) upAt = now;
        else if (now - upAt >= LAPSES_MS) again = false;
        else if (front && now - upAt >= UP_MS && house.outputs().equals(heardOn)) play();
        if (part != null && now - rightAt >= RIGHT_MS) { rightAt = now; house.mayRead(part); }
        if (stage == Stage.PREPARING && now >= by) { broken("TimedOut"); return; }
        if (waits && now >= by) { broken("TimedOut"); return; }
        if (stage == Stage.ENDED && want && front) byItself(page.tick(passed));
        if (playing && now - savedAt >= SAVE_EVERY_MS) { rebuilt = false; save(TICK); }
        if (!settle.open()) return;
        // Nothing is drawn while the view is behind: the picture has its time when it is back.
        if (!front && !settle.waitsForAnswer()) { settle.hold(now); return; }
        if (!slow && settle.waits(now) >= SLOW_MS) {
            slow = true;
            page.note(SLOW);
            library.tell("stalled|" + item());
            screen.redraw();
        }
        if (!settle.late(now)) return;
        if (!rebuilt) { rebuilt = true; again(); return; }
        if (settle.waitsForAnswer()) { broken("Playback"); return; }
        blind();
    }

    private long now() {
        long at = playing ? pos + (house.nanos() - posNs) / 1_000_000 : pos;
        return dur > 0 ? Math.min(at, dur) : at;
    }

    private void place(long ms, long ns) { pos = sure = Math.max(0, ms); posNs = ns; }

    private long item() { return part == null ? 0 : part.item; }

    private void save(int because) {
        if (!known || part == null) return;
        savedAt = house.ms();
        journal.store(part.item, sure, Math.max(0, dur), because);
    }

    private void report() {
        int phase = stage == Stage.ENDED ? OVER : stage != Stage.READY ? OPENING
            : want && ear == Ear.HELD && settle.open() ? BUFFERING : playing && started ? PLAYING : PAUSED;
        long at = settle.open() ? settle.target() : pos;
        page.state(phase, at, posNs, dur, audio, sub);
        library.tell("state|" + item() + "|" + phase + "|" + at + "|" + posNs + "|" + dur + "|" + audio + "|" + sub);
        screen.redraw();
    }

    // ---- the end ----

    /** Saves the place and ends, once: the sound first, then the last picture, the player, the focus and the journal. */
    void quit() {
        if (closing != Closing.NO) return;
        closing = Closing.PAUSING;
        want = waits = false;
        if (came != null) { came.close(); came = null; }
        pump();
        if (!stopping) still();
    }

    private void still() {
        closing = Closing.STILL;
        by = house.ms() + STILL_MS;
        if (part != null && part.video && stage == Stage.READY && !blank && !settle.open()) screen.still(); else stilled();
    }

    void stilled() {
        if (closing != Closing.STILL) return;
        if (stage != Stage.ENDED) save(END);
        closing = Closing.RELEASING;
        focus.drop();
        ear = Ear.NONE;
        letGo(this::finish);
    }

    private void finish() {
        closing = Closing.FINISHING;
        by = house.ms() + FINISH_MS;
        if (part != null) part.close();
        journal.finish();
    }

    void finished(boolean durable) {
        if (closing != Closing.FINISHING) return;
        closing = Closing.DONE;
        // What hangs may still be heard or hold the list: that it is closed is known when its process is gone, not before.
        library.tell((stuck ? "last|" : "closed|") + (durable ? 1 : 0));
        if (stuck) house.end(); else house.left();
    }

    private void close(long now) {
        if (now < by) return;
        if (closing == Closing.STILL) stilled();
        // The journal's thread still holds the list's lock: only with this process does it go, else no other title could start.
        else if (closing == Closing.FINISHING) { stuck = true; finished(false); }
    }

    /** The system's player isn't silent or isn't gone in time: the last place that was sure is saved, and the process goes. */
    private void hang() {
        stuck = true;
        stopping = false;
        leaving = Leaving.NO;
        then = null;
        if (came != null) { came.close(); came = null; }
        settle.forget();
        if (closing != Closing.RELEASING) save(END);
        focus.drop();
        ear = Ear.NONE;
        permits.incrementAndGet();
        finish();
    }
}
