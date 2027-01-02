package xyz.pocketui.app;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.atomic.AtomicLong;

/** What starts the sound and what ends it, with everything around it played by hand. */
public final class MediaCoreTest {
    private static int checks;
    private static void is(Object got, Object want, String what) {
        checks++;
        if (!(want == null ? got == null : want.equals(got))) throw new AssertionError(what + ": " + got + ", not " + want);
    }

    private static final class Title extends MediaCore.Part {
        boolean closed;
        Title(long item, int index, boolean video, long at) { super(item, index, video, at, "about " + item); }
        @Override void close() { closed = true; }
    }

    /** A stage with a core on it. */
    private static final class Stage implements MediaCore.Players, MediaCore.Focus, MediaCore.Screen, MediaCore.Page, MediaCore.Journal, MediaCore.Library, MediaCore.House {
        long ms = 1_000;
        int grant = HELD, pg, asks, drops, stills, made, left, killed, wantsAudio = -1, wantsText = -2, rights;
        long partAsked = -1, permit;
        AtomicLong permits;
        boolean room = true, stillsAnswer = true, finishes = true, releases = true, resumes, screen = true;
        String outputs = "speaker";
        long[] afterEnd = {MediaCore.NOTHING, 0}, onTick = {MediaCore.NOTHING, 0};
        /** What was asked of any player, with its number. */
        final List<String> all = new ArrayList<>();
        MediaCore.Part asked;
        final List<String> player = new ArrayList<>(), saved = new ArrayList<>(), told = new ArrayList<>(), notes = new ArrayList<>(), shown = new ArrayList<>();
        final MediaCore core = new MediaCore(this, this, this, this, this, this, this);
        int phase = -1;

        // The player made last writes down what it is told; the test gives its answers.
        @Override public MediaCore.Player make(int pg, MediaCore.Part part, int audio, AtomicLong permits) {
            if (!room) return null;
            this.pg = pg; this.permits = permits; made++;
            player.clear();
            return new MediaCore.Player() {
                @Override public void prepare() { all.add(pg + " prepare"); player.add("prepare" + (audio >= 0 ? " " + audio : "")); }
                @Override public void start(long permit) { all.add(pg + " start"); Stage.this.permit = permit; player.add("start"); }
                @Override public void pause() { all.add(pg + " pause"); player.add("pause"); }
                @Override public void seek(long ms) { player.add("seek " + ms); }
                @Override public void surface() { player.add("surface"); }
                @Override public void volume(float of) { player.add("volume " + of); }
                @Override public void text(int track) { player.add("text " + track); }
                @Override public void release() { all.add(pg + " release"); player.add("release"); if (releases) core.released(pg); }
            };
        }
        @Override public int ask() { asks++; return grant; }
        @Override public void drop() { drops++; }
        @Override public void open(int pg) {}
        @Override public void prepared(int pg) {}
        @Override public void drop(int pg) {}
        @Override public void still() { stills++; if (stillsAnswer) core.stilled(); }
        @Override public void redraw() {}
        @Override public void take(MediaCore.Part part) {}
        @Override public void state(int phase, long posMs, long atNs, long durMs, int audio, int sub) { this.phase = phase; }
        @Override public long[] tracks(String lines, int audio) { return wantsText > -2 ? new long[] {MediaCore.TEXT, wantsText} : new long[] {wantsAudio < 0 ? MediaCore.NOTHING : MediaCore.AUDIO, wantsAudio}; }
        @Override public void words(String shown) { this.shown.add(shown); }
        @Override public void note(int what) { if (what != 0) notes.add("" + what); }
        @Override public long[] ended() { return afterEnd; }
        @Override public long[] tick(long ms) { return onTick; }
        @Override public boolean resumes() { return resumes; }
        @Override public boolean screenOn() { return screen; }
        @Override public String outputs() { return outputs; }
        @Override public void store(long item, long posMs, long durMs, int why) { saved.add(item + "@" + posMs + " " + "TPSWLE".charAt(why)); }
        @Override public void finish() { if (finishes) core.finished(true); }
        @Override public void tell(String what) { if (!what.startsWith("state|") && !what.startsWith("tracks|")) told.add(what); }
        @Override public void part(long n, int index) { partAsked = n; }
        @Override public long ms() { return ms; }
        @Override public long nanos() { return ms * 1_000_000; }
        @Override public void left() { left++; }
        @Override public void end() { killed++; }
        @Override public void awake(boolean on) {}
        @Override public void mayRead(MediaCore.Part part) { rights++; asked = part; }

        void wait(int ms) { for (int i = 0; i < ms; i += 100) { this.ms += 100; core.tick(); } }
        String last() { return player.isEmpty() ? "" : player.get(player.size() - 1); }
        String save() { return saved.isEmpty() ? "" : saved.get(saved.size() - 1); }
        void press(int op, long arg) { core.act(new long[] {op, arg}); }
        /** The jump that is out arrives with its picture. */
        void lands(long at) { core.seeking(pg); core.sought(pg, at, nanos()); shows(); }
        /** A picture arrives and is drawn. */
        void shows() { core.frame(pg, core.turn()); }
        void runs(long at) { core.started(pg, at, nanos()); }
        /** A film of an hour that plays from `at`. */
        Stage film(long at) {
            core.begin(new Title(1, 0, true, at));
            core.prepared(pg, 3_600_000, "", 1);
            lands(at);
            runs(at);
            return this;
        }
    }

    public static void main(String[] args) {
        aFilmStartsAtItsPlaceAndOnlyWithEverythingThere();
        aLateGainDoesNotUndoAPause();
        onlyAShortLossGoesOnByItself();
        whatNeedsAPersonAgain();
        aPermitTakenBackIsWorthNothing();
        theLatestJumpWins();
        aLostSurfaceAsksAgain();
        jumpsThatDoNotArrive();
        thePlaceIsSaved();
        anErrorIsNoEnd();
        theNextTitle();
        anotherSoundTrack();
        backEndsOnce();
        whatHangsIsLeftBehind();
        aWishIsNoPlace();
        oneSoundAtATime();
        nothingGoesOnByItselfAfterAPause();
        noSoundWithoutAPicture();
        aFolderTakenBack();
        afterSleepItGoesOnOnlyWhereThatIsWanted();
        afterSleepItGoesOnOnlyWhereItWasHeard();
        theWishToGoOnLapsesSoonAfterWaking();
        System.out.println("MediaCoreTest: " + checks + " checks");
    }

    private static void aFilmStartsAtItsPlaceAndOnlyWithEverythingThere() {
        Stage s = new Stage();
        s.core.begin(new Title(1, 0, true, 90_000));
        is(s.player.toString(), "[prepare]", "only prepared so far");
        s.core.prepared(s.pg, 3_600_000, "", 1);
        is(s.last(), "seek 90000", "the saved place first");
        s.core.seeking(s.pg);
        s.core.sought(s.pg, 90_000, s.nanos());
        is(s.last(), "seek 90000", "no sound before there is a picture");
        is(s.phase, MediaCore.BUFFERING, "said so");
        s.shows();
        is(s.last(), "start", "now");
        s.runs(90_000);
        is(s.phase, MediaCore.PLAYING, "plays");
        is(s.saved.size(), 0, "being where it was needs no saving");

        Stage music = new Stage();
        music.core.begin(new Title(1, 0, false, 5_000));
        music.core.prepared(music.pg, 200_000, "", 0);
        music.core.seeking(music.pg);
        music.core.sought(music.pg, 5_000, music.nanos());
        is(music.last(), "start", "a song waits for no picture");

        Stage no = new Stage();
        no.grant = MediaCore.Focus.NO;
        no.core.begin(new Title(1, 0, true, 0));
        no.core.prepared(no.pg, 1_000, "", 1);
        no.lands(0);
        is(no.player.contains("start"), false, "Android said no to the sound");
        is(no.phase, MediaCore.PAUSED, "it stays paused");
        no.grant = MediaCore.Focus.HELD;
        no.press(MediaCore.PLAY, 0);
        is(no.last(), "start", "a person asks again");
    }

    private static void aLateGainDoesNotUndoAPause() {
        Stage s = new Stage();
        s.grant = MediaCore.Focus.LATER;
        s.core.begin(new Title(1, 0, true, 0));
        s.core.prepared(s.pg, 3_600_000, "", 1);
        s.lands(0);
        is(s.player.contains("start"), false, "someone is on the phone");
        s.press(MediaCore.STOP, 0);
        s.core.focusBack();
        is(s.player.contains("start"), false, "the call is over, but the player had paused");
        is(s.drops > 0, true, "the wish for the sound was taken back");

        Stage kept = new Stage();
        kept.grant = MediaCore.Focus.LATER;
        kept.core.begin(new Title(1, 0, true, 0));
        kept.core.prepared(kept.pg, 3_600_000, "", 1);
        kept.lands(0);
        kept.core.focusBack();
        is(kept.last(), "start", "nobody paused: it starts when the call is over");
    }

    private static void onlyAShortLossGoesOnByItself() {
        Stage s = new Stage().film(0);
        s.core.focusAway();
        is(s.last(), "pause", "a short loss pauses");
        s.core.paused(s.pg, 4_000, s.nanos());
        s.core.focusBack();
        is(s.last(), "start", "and goes on");
        s.runs(4_000);
        s.core.focusAway();
        s.core.paused(s.pg, 5_000, s.nanos());
        s.press(MediaCore.STOP, 0);
        s.core.focusBack();
        is(s.last(), "pause", "paused by hand meanwhile: it doesn't");

        Stage duck = new Stage().film(0);
        duck.core.focusDuck();
        is(duck.last(), "volume 0.2", "quieter under a voice");
        duck.core.focusBack();
        is(duck.last(), "volume 1.0", "and back");
        is(duck.player.contains("pause"), false, "without a pause");
    }

    private static void whatNeedsAPersonAgain() {
        for (String cause : new String[] {"lost for good", "headphones gone", "screen off", "behind"}) {
            Stage s = new Stage().film(0);
            switch (cause) {
                case "lost for good": s.core.focusGone(); break;
                case "headphones gone": s.core.stop(MediaCore.PAUSE); break;
                case "screen off": s.core.stop(MediaCore.SLEEP); break;
                default: s.core.front(false);
            }
            is(s.last(), "pause", cause);
            s.core.paused(s.pg, 7_000, s.nanos());
            is(s.save(), "1@7000 " + (cause.equals("screen off") || cause.equals("behind") ? "L" : "P"), cause + ": the place is saved");
            int before = s.player.size();
            s.core.front(true);
            s.core.focusBack();
            s.wait(20_000);
            is(s.player.subList(before, s.player.size()).contains("start"), false, cause + ": nothing starts by itself");
            s.press(MediaCore.PLAY, 0);
            is(s.last(), "start", cause + ": a key does");
        }
        Stage behind = new Stage();
        behind.core.begin(new Title(1, 0, false, 0));
        behind.core.front(false);
        behind.core.prepared(behind.pg, 60_000, "", 0);
        is(behind.player.contains("start"), false, "left while it was opening");
    }

    /** The lid closes on what plays; either of Android's two words for that may come first. */
    private static void afterSleepItGoesOnOnlyWhereThatIsWanted() {
        for (String cause : new String[] {"pause first", "screen off first", "setting off", "paused by hand", "headphones unplugged", "another app", "still opening"}) {
            Stage s = new Stage();
            s.resumes = !cause.equals("setting off");
            s.outputs = "headphones";
            if (cause.equals("still opening")) s.core.begin(new Title(1, 0, true, 0)); else s.film(0);
            if (cause.equals("paused by hand")) s.press(MediaCore.STOP, 0);
            s.screen = cause.equals("another app");
            if (cause.equals("screen off first")) s.core.screenOff();
            s.core.front(false);
            s.core.screenOff();
            if (cause.equals("still opening")) {
                s.core.prepared(s.pg, 3_600_000, "", 1);
                s.lands(0);
            } else {
                s.core.paused(s.pg, 7_000, s.nanos());
            }
            if (cause.equals("headphones unplugged")) s.core.stop(MediaCore.PAUSE);
            int before = s.player.size();
            s.wait(5_000);
            s.screen = true;
            s.core.front(true);
            s.wait((int) MediaCore.UP_MS - 100);
            is(s.player.subList(before, s.player.size()).contains("start"), false, cause + ": not right away");
            s.wait(500);
            is(s.player.subList(before, s.player.size()).contains("start"), cause.endsWith("first"), cause);
        }
    }

    /** A film that played on {@code headphones} as the screen went off, and is still. */
    private static Stage asleep() {
        Stage s = new Stage();
        s.resumes = true;
        s.outputs = "headphones";
        s.film(0);
        s.screen = false;
        s.core.screenOff();
        s.core.paused(s.pg, 7_000, s.nanos());
        s.wait(60_000);
        return s;
    }

    private static void afterSleepItGoesOnOnlyWhereItWasHeard() {
        for (String now : new String[] {"headphones", "speaker", "headphones, tv"}) {
            Stage s = asleep();
            s.outputs = now;
            int before = s.player.size();
            s.screen = true;
            s.wait((int) MediaCore.UP_MS + 500);
            is(s.player.subList(before, s.player.size()).contains("start"), now.equals("headphones"), "the sound goes to " + now);
        }
    }

    private static void theWishToGoOnLapsesSoonAfterWaking() {
        Stage s = asleep();
        s.outputs = "speaker";
        int before = s.player.size();
        s.screen = true;
        s.wait((int) MediaCore.LAPSES_MS + 500);
        s.outputs = "headphones";
        s.wait(5_000);
        is(s.player.subList(before, s.player.size()).contains("start"), false, "the same output again, but too late");
    }

    private static void aPermitTakenBackIsWorthNothing() {
        Stage s = new Stage();
        s.core.begin(new Title(1, 0, true, 0));
        s.core.prepared(s.pg, 3_600_000, "", 1);
        s.lands(0);
        is(s.permits.get(), s.permit, "the start may happen");
        s.core.stop(MediaCore.PAUSE);
        is(s.permits.get() == s.permit, false, "a start still on its way to the player finds its permit gone");
        s.runs(0);
        is(s.phase, MediaCore.PAUSED, "and a late word of it changes nothing");
    }

    private static void theLatestJumpWins() {
        Stage s = new Stage().film(100_000);
        s.press(MediaCore.SEEK_BY, 10_000);
        is(Arrays.asList("pause", "seek 110000"), s.player.subList(s.player.size() - 2, s.player.size()), "still, then the jump");
        s.press(MediaCore.SEEK_BY, 10_000);
        s.press(MediaCore.SEEK_BY, 10_000);
        is(s.last(), "seek 110000", "one at a time");
        s.core.seeking(s.pg);
        s.shows();
        s.core.sought(s.pg, 110_000, s.nanos());
        is(s.last(), "seek 130000", "then the last wish, counted from the ones before");
        s.core.paused(s.pg, 100_000, s.nanos());
        s.shows();
        is(s.last(), "seek 130000", "a picture of the jump before is none of this one");
        s.core.seeking(s.pg);
        s.shows();
        is(s.last(), "seek 130000", "the picture may come first");
        s.core.sought(s.pg, 129_800, s.nanos());
        is(s.last(), "start", "both there");
        is(s.save(), "1@129800 S", "saved where the player really is");
    }

    private static void aLostSurfaceAsksAgain() {
        Stage s = new Stage().film(0);
        s.press(MediaCore.SEEK_TO, 50_000);
        s.core.seeking(s.pg);
        s.core.surface(s.pg);
        is(s.last(), "surface", "the new surface, but no second jump beside the first");
        s.core.sought(s.pg, 50_000, s.nanos());
        is(s.last(), "seek 50000", "the picture went to the old surface: once more");
        s.lands(50_000);
        is(s.last(), "start", "and on");
        s.runs(50_000);
        s.core.surface(s.pg);
        is(s.last(), "seek 50000", "lost in the middle of the film: the picture is asked for");

        Stage early = new Stage();
        early.core.begin(new Title(1, 0, true, 0));
        early.core.surface(early.pg);
        is(early.player.toString(), "[prepare]", "a player that prepares is left alone");
    }

    private static void jumpsThatDoNotArrive() {
        Stage s = new Stage().film(0);
        s.press(MediaCore.SEEK_TO, 60_000);
        s.core.paused(s.pg, 1_000, s.nanos());
        s.wait(4_900);
        is(s.made, 1, "it has its time");
        s.wait(200);
        is(s.made, 2, "no answer for five seconds: another player");
        s.core.prepared(s.pg, 3_600_000, "", 1);
        is(s.last(), "seek 60000", "for the same place");
        s.wait(5_100);
        is(s.told.contains("failed|1|Playback"), true, "twice: the title can't be played");

        Stage dark = new Stage().film(0);
        dark.press(MediaCore.SEEK_TO, 60_000);
        dark.core.paused(dark.pg, 1_000, dark.nanos());
        dark.core.seeking(dark.pg);
        dark.core.sought(dark.pg, 60_000, dark.nanos());
        dark.wait(1_600);
        is(dark.made, 2, "no picture: once more from new");
        dark.core.prepared(dark.pg, 3_600_000, "", 1);
        dark.core.seeking(dark.pg);
        dark.core.sought(dark.pg, 60_000, dark.nanos());
        dark.wait(1_600);
        is(dark.made, 2, "but only once");
        is(dark.phase, MediaCore.PAUSED, "then it rests");
        is(dark.notes.contains("" + MediaCore.NO_PICTURE), true, "and says why");

        Stage slow = new Stage();
        slow.core.begin(new Title(1, 0, true, 0));
        slow.wait(14_900);
        is(slow.told.size(), 0, "a slow card");
        slow.wait(200);
        is(slow.told.get(0), "failed|1|TimedOut", "a card that doesn't answer");
        is(slow.left, 1, "and back");
    }

    private static void thePlaceIsSaved() {
        Stage s = new Stage().film(0);
        for (int i = 1; i <= 25; i++) {
            s.wait(1_000);
            s.core.position(s.pg, i * 1_000, s.nanos());
        }
        is(s.saved.toString().contains("T"), true, "every ten seconds");
        is(s.saved.size(), 2, "and no more often");
        s.press(MediaCore.STOP, 0);
        s.core.paused(s.pg, 25_100, s.nanos());
        is(s.save(), "1@25100 P", "where the player stopped");
        is(s.stills, 1, "with its picture");
        s.core.front(false);
        is(s.save(), "1@25100 L", "again when the view goes");
    }

    private static void anErrorIsNoEnd() {
        Stage s = new Stage().film(0);
        s.afterEnd = new long[] {MediaCore.GO, 1};
        int was = s.pg;
        s.core.failed(was, "Playback");
        s.core.ended(was);
        is(s.partAsked, -1L, "the next episode doesn't start after an error");
        is(s.told.contains("ended|1"), false, "and the title isn't called watched");
        is(s.told.contains("failed|1|Playback"), true, "the library knows");
    }

    private static void theNextTitle() {
        Stage s = new Stage().film(0);
        s.afterEnd = new long[] {MediaCore.GO, 1};
        s.core.ended(s.pg);
        is(s.save(), "1@3600000 E", "the end is a place too");
        long n = s.partAsked;
        Title late = new Title(7, 1, true, 0), right = new Title(2, 1, true, 0);
        s.press(MediaCore.GO, 2);
        s.core.part(n, late, "");
        is(late.closed, true, "an answer to a question of before is only closed");
        is(s.made, 1, "and plays nothing");
        s.core.part(s.partAsked, right, "");
        is(s.made, 2, "the right one is opened");
        s.core.prepared(s.pg, 1_800_000, "", 1);
        s.lands(0);
        is(s.last(), "start", "and plays by itself");
        s.press(MediaCore.QUIT, 0);
        Title gone = new Title(9, 1, true, 0);
        s.core.part(s.partAsked, gone, "");
        is(gone.closed, true, "after the end nothing opens");

        Stage off = new Stage().film(0);
        off.core.ended(off.pg);
        off.core.front(false);
        off.onTick = new long[] {MediaCore.GO, 1};
        off.wait(30_000);
        is(off.partAsked, -1L, "nobody looks: the count stands still");

        Stage refused = new Stage().film(0);
        refused.press(MediaCore.GO, 1);
        refused.core.part(refused.partAsked, null, "Permission");
        refused.core.paused(refused.pg, 100, refused.nanos());
        is(refused.told.contains("failed|1|Permission"), true, "the folder's right was taken back");
        is(refused.left, 1, "back to the library, which asks for the folder");
        is(refused.saved.contains("1@0 W"), true, "the place of the one before is saved");
    }

    private static void anotherSoundTrack() {
        Stage s = new Stage().film(0);
        s.press(MediaCore.STOP, 0);
        s.core.paused(s.pg, 42_000, s.nanos());
        s.press(MediaCore.AUDIO, 3);
        is(s.player.toString(), "[prepare 3]", "a new player with that track");
        s.core.prepared(s.pg, 3_600_000, "", 3);
        s.core.ended(s.pg - 1);
        is(s.told.contains("ended|1"), false, "the end the old player still tells is nobody's");
        s.lands(42_000);
        is(s.player.contains("seek 42000"), true, "at the same place");
        is(s.player.contains("start"), false, "and as paused as before");

        Stage own = new Stage();
        own.wantsAudio = 2;
        own.core.begin(new Title(1, 0, true, 30_000));
        own.core.prepared(own.pg, 3_600_000, "", 1);
        is(own.player.toString(), "[prepare 2]", "the series is heard in the language chosen before");
        own.wantsText = 4;
        own.core.prepared(own.pg, 3_600_000, "", 2);
        is(own.made, 2, "once is enough");
        is(own.player.contains("text 4"), true, "with the subtitles chosen before");
        is(own.last(), "seek 30000", "from its place");
    }

    private static void backEndsOnce() {
        Stage s = new Stage().film(0);
        s.stillsAnswer = false;
        s.press(MediaCore.QUIT, 0);
        s.press(MediaCore.QUIT, 0);
        s.core.quit();
        is(s.last(), "pause", "the sound first");
        s.core.paused(s.pg, 12_345, s.nanos());
        is(s.told.contains("closed|1"), false, "not yet closed");
        s.wait(600);
        is(s.save(), "1@12345 E", "a picture that doesn't come holds nobody up");
        is(s.last(), "release", "the player goes");
        is(s.told.toString(), "[ready|1, settled|1|0, closed|1]", "closed once, and saved");
        is(s.left, 1, "one way back");
        s.core.quit();
        s.wait(10_000);
        is(s.left, 1, "whatever comes after");
        is(s.killed, 0, "and the process stays");
    }

    private static void whatHangsIsLeftBehind() {
        Stage s = new Stage().film(0);
        s.core.position(s.pg, 9_000, s.nanos());
        s.core.stop(MediaCore.PAUSE);
        s.wait(1_400);
        is(s.killed, 0, "a slow pause");
        s.wait(200);
        is(s.save(), "1@9000 E", "the last place that was sure");
        is(s.told.contains("last|1"), true, "the library hears of it, for when the process is gone");
        is(s.told.contains("closed|1"), false, "not that it is closed: it can still be heard");
        is(s.killed, 1, "it ends itself");

        Stage release = new Stage().film(0);
        release.releases = false;
        release.press(MediaCore.QUIT, 0);
        release.core.paused(release.pg, 5_000, release.nanos());
        release.wait(1_700);
        is(release.killed, 1, "a player that isn't let go could still be heard");

        Stage card = new Stage().film(0);
        card.finishes = false;
        card.press(MediaCore.QUIT, 0);
        card.core.paused(card.pg, 5_000, card.nanos());
        card.wait(5_100);
        is(card.told.contains("last|0"), true, "a card that doesn't answer: nobody claims it is saved");
        is(card.told.toString().contains("closed|"), false, "nor that it is closed, while the list is still locked");
        is(card.killed, 1, "the lock goes with the process");
        is(card.left, 0, "which doesn't stay behind the library");
        card.core.finished(true);
        is(card.told.toString().contains("|1]"), false, "said once");
        is(card.killed, 1, "ended once");

        Stage full = new Stage();
        full.room = false;
        full.core.begin(new Title(1, 0, true, 0));
        is(full.told.contains("failed|1|Busy"), true, "too many players still ending");

        MediaPlayerLoop.Room room = new MediaPlayerLoop.Room(3, 2);
        is(room.enter() && room.enter(), true, "two");
        room.leaves();
        is(room.enter(), true, "a third while one ends");
        is(room.enter(), false, "no fourth");
        room.leaves();
        room.left();
        room.leaves();
        is(room.enter(), false, "two hang: no more");
        room.left();
        is(room.enter(), true, "one came through");
    }

    private static void aWishIsNoPlace() {
        // Ten minutes into a film of an hour someone jumps almost to its end, and the jump never arrives.
        Stage s = new Stage().film(600_000);
        s.press(MediaCore.SEEK_TO, 3_500_000);
        s.core.paused(s.pg, 600_000, s.nanos());
        s.wait(5_100);
        is(s.made, 2, "tried once more from new");
        s.core.prepared(s.pg, 3_600_000, "", 1);
        s.wait(5_100);
        is(s.told.contains("failed|1|Playback"), true, "and given up");
        is(s.save(), "1@600000 E", "the film goes on where it was seen, not where nobody got to");

        // The player answers, but no picture comes.
        Stage dark = new Stage().film(600_000);
        for (int i = 0; i < 2; i++) {
            if (i == 0) { dark.press(MediaCore.SEEK_TO, 3_500_000); dark.core.paused(dark.pg, 600_000, dark.nanos()); }
            else dark.core.prepared(dark.pg, 3_600_000, "", 1);
            dark.core.seeking(dark.pg);
            dark.core.sought(dark.pg, 3_500_000, dark.nanos());
            dark.wait(1_600);
        }
        is(dark.save(), "1@600000 P", "saved where the last picture was");
        dark.press(MediaCore.QUIT, 0);
        is(dark.save(), "1@600000 E", "and so at the end");

        // Left while the jump is still out, and while the second player is only opening.
        Stage out = new Stage().film(600_000);
        out.press(MediaCore.SEEK_TO, 3_500_000);
        out.core.paused(out.pg, 600_000, out.nanos());
        out.press(MediaCore.QUIT, 0);
        is(out.save(), "1@600000 E", "left meanwhile");
        Stage again = new Stage().film(600_000);
        again.press(MediaCore.SEEK_TO, 3_500_000);
        again.core.paused(again.pg, 600_000, again.nanos());
        again.wait(5_100);
        again.press(MediaCore.QUIT, 0);
        is(again.save(), "1@600000 E", "left while it is tried again");
        Stage hangs = new Stage().film(600_000);
        hangs.press(MediaCore.SEEK_TO, 3_500_000);
        hangs.wait(1_600);
        is(hangs.save(), "1@600000 E", "it doesn't even pause for the jump");

        Stage there = new Stage().film(600_000);
        there.press(MediaCore.SEEK_TO, 3_500_000);
        there.core.paused(there.pg, 600_000, there.nanos());
        there.lands(3_500_000);
        is(there.save(), "1@3500000 S", "a jump that arrives is a place");

        // The end of the place before the jump says nothing about the one jumped to.
        Stage end = new Stage().film(3_599_000);
        end.press(MediaCore.SEEK_TO, 60_000);
        end.core.ended(end.pg);
        is(end.told.contains("ended|1"), false, "back from the last second");
    }

    /** No player may be made while the one before can still be heard. */
    private static void oneSoundAtATime() {
        for (String how : new String[] {"title", "sound track"}) {
            Stage s = new Stage().film(0);
            s.releases = false;
            int old = s.pg;
            Title next = new Title(2, 1, true, 0);
            if (how.equals("title")) { s.press(MediaCore.GO, 1); s.core.part(s.partAsked, next, ""); } else s.press(MediaCore.AUDIO, 3);
            is(s.last(), "pause", how + ": silence first");
            is(s.made, 1, how + ": nothing new yet");
            s.core.words(old, "late"); s.core.silent(old); s.core.ended(old); s.core.started(old, 5, 5);
            is(s.notes.toString() + s.told, "[][ready|1, settled|1|0]", how + ": what the old one still says is nobody's");
            is(s.shown.contains("late"), false, how + ": its subtitles as well");
            s.core.paused(old, 7_000, s.nanos());
            is(s.last(), "release", how + ": silent, so it may go");
            is(s.made, 1, how + ": but it isn't gone yet");
            s.core.released(old);
            is(s.made, 2, how + ": now the next one");
            is(s.all.toString(), "[1 prepare, 1 start, 1 pause, 1 release, 2 prepare]", how + ": in this order");

            Stage stuck = new Stage().film(0);
            stuck.releases = false;
            if (how.equals("title")) { stuck.press(MediaCore.GO, 1); stuck.core.part(stuck.partAsked, next = new Title(2, 1, true, 0), ""); } else stuck.press(MediaCore.AUDIO, 3);
            stuck.core.paused(stuck.pg, 7_000, stuck.nanos());
            stuck.wait(1_600);
            is(stuck.made, 1, how + ": one that doesn't go gets no second beside it");
            is(stuck.killed, 1, how + ": its process ends");
            is(stuck.told.contains("last|1") && !stuck.told.toString().contains("closed|"), true, how + ": and nobody says before that it is closed");
            if (how.equals("title")) is(next.closed, true, "the next title's file is closed");

            Stage deaf = new Stage().film(0);
            if (how.equals("title")) deaf.press(MediaCore.GO, 1); else deaf.press(MediaCore.AUDIO, 3);
            deaf.wait(1_600);
            is(deaf.made + "" + deaf.killed, "11", how + ": one that doesn't even pause");

            Stage error = new Stage().film(0);
            error.releases = false;
            if (how.equals("title")) { error.press(MediaCore.GO, 1); error.core.part(error.partAsked, new Title(2, 1, true, 0), ""); } else error.press(MediaCore.AUDIO, 3);
            error.core.failed(error.pg, "Playback");
            is(error.last(), "release", how + ": an error instead of the pause");
            is(error.made, 1, how + ": still waits for it to be gone");
            error.core.released(error.pg);
            is(error.made, 2, how + ": then goes on");
        }
        Stage s = new Stage().film(0);
        s.releases = false;
        s.press(MediaCore.GO, 1);
        s.core.paused(s.pg, 5_000, s.nanos());
        s.press(MediaCore.QUIT, 0);
        is(s.told.contains("closed|1"), false, "left while it goes: not closed yet");
        s.core.released(s.pg);
        is(s.told.contains("closed|1"), true, "now");
        is(s.killed, 0, "and nothing hangs");

        Stage error = new Stage().film(0);
        error.releases = false;
        error.core.failed(error.pg, "Playback");
        is(error.told.toString().contains("closed"), false, "after an error the player has to be gone as well");
        error.core.released(error.pg);
        is(error.told.contains("closed|1"), true, "then it is closed");

        MediaBridge.Last last = new MediaBridge.Last();
        is(last.word(), null, "gone without a word");
        is(last.hears("ended|1"), false, "an ordinary word");
        is(last.hears("last|1"), true, "kept until the process is gone");
        is(last.word(), "closed|1", "then it is the end, and saved");
    }

    private static void nothingGoesOnByItselfAfterAPause() {
        for (String cause : new String[] {"headphones", "focus", "behind"}) {
            Stage s = new Stage();
            s.core.begin(new Title(1, 0, false, 0));
            s.core.prepared(s.pg, 200_000, "", 0);
            s.runs(0);
            s.afterEnd = new long[] {MediaCore.GO, 1};
            if (cause.equals("headphones")) s.core.stop(MediaCore.PAUSE); else if (cause.equals("focus")) s.core.focusGone(); else s.core.front(false);
            int asks = s.asks;
            // The song's end was on its way already.
            s.core.ended(s.pg);
            s.core.paused(s.pg, 200_000, s.nanos());
            s.core.part(s.partAsked, new Title(2, 1, false, 0), "");
            s.core.prepared(s.pg, 180_000, "", 0);
            s.wait(5_000);
            is(s.made, 2, cause + ": the next song is there");
            is(s.all.contains("2 start"), false, cause + ": but silent");
            is(s.asks, asks, cause + ": and the sound isn't asked for");
            s.core.front(true);
            s.press(MediaCore.PLAY, 0);
            is(s.last(), "start", cause + ": a key starts it");
        }
        Stage call = new Stage();
        call.core.begin(new Title(1, 0, false, 0));
        call.core.prepared(call.pg, 200_000, "", 0);
        call.runs(0);
        call.afterEnd = new long[] {MediaCore.GO, 1};
        call.core.focusAway();
        call.core.ended(call.pg);
        call.core.part(call.partAsked, new Title(2, 1, false, 0), "");
        call.core.prepared(call.pg, 180_000, "", 0);
        is(call.all.contains("2 start"), false, "someone is on the phone");
        call.core.focusBack();
        is(call.last(), "start", "a short interruption still goes on by itself");

        Stage on = new Stage();
        on.core.begin(new Title(1, 0, false, 0));
        on.core.prepared(on.pg, 200_000, "", 0);
        on.runs(0);
        on.afterEnd = new long[] {MediaCore.GO, 1};
        on.core.ended(on.pg);
        on.core.part(on.partAsked, new Title(2, 1, false, 0), "");
        on.core.prepared(on.pg, 180_000, "", 0);
        is(on.last(), "start", "an album that plays goes on");

        Stage count = new Stage().film(0);
        count.core.ended(count.pg);
        count.core.stop(MediaCore.PAUSE);
        count.onTick = new long[] {MediaCore.GO, 1};
        count.wait(30_000);
        is(count.partAsked, -1L, "headphones gone during the count: it stands still");
        count.press(MediaCore.GO, 1);
        count.core.part(count.partAsked, new Title(2, 1, true, 0), "");
        count.core.prepared(count.pg, 180_000, "", 0);
        count.lands(0);
        is(count.last(), "start", "a key goes on");
    }

    private static void noSoundWithoutAPicture() {
        // The picture arrives, but the screen can't draw it.
        Stage s = new Stage();
        s.core.begin(new Title(1, 0, true, 90_000));
        s.core.prepared(s.pg, 3_600_000, "", 1);
        s.core.seeking(s.pg);
        s.core.sought(s.pg, 90_000, s.nanos());
        is(s.all.contains("1 start"), false, "arrived is not drawn");
        s.core.blind(s.pg, s.core.turn());
        is(s.notes.contains("" + MediaCore.NO_PICTURE), true, "says why");
        s.press(MediaCore.PLAY, 0);
        is(s.last(), "seek 90000", "a key asks for the picture again");
        is(s.all.contains("1 start"), false, "and starts no sound alone");
        s.core.seeking(s.pg);
        s.core.sought(s.pg, 90_000, s.nanos());
        s.core.blind(s.pg, s.core.turn());
        s.core.focusBack();
        s.wait(3_000);
        is(s.all.contains("1 start"), false, "still none");
        s.press(MediaCore.PLAY, 0);
        s.lands(90_000);
        is(s.last(), "start", "the picture is back, and the sound with it");

        // The screen fails while a jump is out, and the next jump comes before the first one's answer.
        Stage two = new Stage().film(10_000);
        two.press(MediaCore.SEEK_TO, 60_000);
        two.core.seeking(two.pg);
        two.core.paused(two.pg, 10_000, two.nanos());
        two.core.blind(two.pg, two.core.turn());
        int old = two.core.turn();
        two.press(MediaCore.SEEK_TO, 120_000);
        two.press(MediaCore.PLAY, 0);
        is(two.last(), "seek 60000", "one at a time, also after an error");
        two.core.sought(two.pg, 60_000, two.nanos());
        two.core.frame(two.pg, old);
        is(two.last(), "seek 120000", "the late answer only lets the second one go");
        is(two.all.toString(), "[1 prepare, 1 start, 1 pause]", "it is no reason to start");
        is(two.told.contains("settled|1|60000"), false, "and no place");
        two.core.blind(two.pg, old);
        two.lands(120_000);
        is(two.last(), "start", "an old picture's error doesn't touch it either: it arrives by itself");
        is(two.save(), "1@120000 S", "at its own place");

        // Given up, and only then answered: nothing is out.
        Stage none = new Stage().film(10_000);
        none.press(MediaCore.SEEK_TO, 60_000);
        none.core.seeking(none.pg);
        none.core.paused(none.pg, 10_000, none.nanos());
        none.core.blind(none.pg, none.core.turn());
        none.core.sought(none.pg, 60_000, none.nanos());
        none.press(MediaCore.PLAY, 0);
        is(none.last(), "seek 10000", "the next one goes out at once");
        none.lands(10_000);
        is(none.last(), "start", "and its answer is its own");

        // The answer never comes: the wish goes to a new player, which owes nothing.
        Stage never = new Stage().film(10_000);
        never.press(MediaCore.SEEK_TO, 60_000);
        never.core.seeking(never.pg);
        never.core.paused(never.pg, 10_000, never.nanos());
        never.core.blind(never.pg, never.core.turn());
        never.press(MediaCore.SEEK_TO, 120_000);
        never.press(MediaCore.PLAY, 0);
        never.wait(5_100);
        is(never.made, 2, "another player");
        never.core.prepared(never.pg, 3_600_000, "", 1);
        is(never.last(), "seek 120000", "for the last wish");
        never.lands(120_000);
        is(never.last(), "start", "there");

        // It goes away in the middle of the film.
        Stage mid = new Stage().film(60_000);
        mid.core.position(mid.pg, 61_000, mid.nanos());
        mid.core.blind(mid.pg - 1, mid.core.turn());
        is(mid.last(), "start", "another player's screen");
        mid.core.blind(mid.pg, mid.core.turn());
        is(mid.last(), "pause", "the sound stops with the picture");
        mid.core.paused(mid.pg, 61_200, mid.nanos());
        is(mid.save(), "1@61200 P", "with its place");
        mid.press(MediaCore.PLAY, 0);
        is(mid.last(), "seek 61200", "and comes back with it");

        // Behind another view nothing is drawn, and that is no failure.
        Stage behind = new Stage().film(0);
        behind.press(MediaCore.SEEK_TO, 60_000);
        behind.core.seeking(behind.pg);
        behind.core.front(false);
        behind.core.paused(behind.pg, 100, behind.nanos());
        behind.core.sought(behind.pg, 60_000, behind.nanos());
        behind.wait(20_000);
        is(behind.made, 1, "nobody gives up on a view that can't draw");
        behind.core.front(true);
        behind.shows();
        behind.press(MediaCore.PLAY, 0);
        is(behind.last(), "start", "it draws when it is back");
    }

    private static void aFolderTakenBack() {
        Stage s = new Stage().film(0);
        s.wait(10_000);
        is(s.rights >= 4 && s.rights <= 6, true, "asked every other second, also of a file that is open");
        s.core.position(s.pg, 9_000, s.nanos());
        s.core.denied(new Title(9, 0, true, 0));
        is(s.last(), "start", "another title's folder");
        s.core.denied(s.asked);
        is(s.last(), "pause", "silent first");
        s.core.paused(s.pg, 9_400, s.nanos());
        is(s.save(), "1@9400 E", "the place is saved");
        is(s.told.contains("failed|1|Permission") && s.told.contains("closed|1"), true, "back to the library, which asks for the folder");
        is(s.left, 1, "once");

        Stage paused = new Stage().film(0);
        paused.press(MediaCore.STOP, 0);
        paused.core.paused(paused.pg, 9_000, paused.nanos());
        int before = paused.rights;
        paused.core.front(false);
        paused.core.front(true);
        paused.wait(100);
        is(paused.rights, before + 1, "asked at once when the view is back, as from Android's settings");
    }
}
