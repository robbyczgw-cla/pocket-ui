package xyz.pocketui.app;

/** Jumps and surfaces, each on its own. */
public final class MediaSurfaceTest {
    private static int checks;
    private static void is(Object got, Object want, String what) {
        checks++;
        if (!want.equals(got)) throw new AssertionError(what + ": " + got + ", not " + want);
    }

    public static void main(String[] args) {
        // A jump needs its answer and a picture from after it was sent.
        MediaSurface.Settle s = new MediaSurface.Settle(5_000, 1_500);
        is(s.open(), false, "nothing out");
        is(s.ask(100, true, 0), 100L, "sent");
        s.frame(s.turn());
        s.began();
        is(s.answered(10), -1L, "nothing more to send");
        is(s.take(), false, "the picture was from before");
        s.frame(s.turn());
        is(s.take(), true, "there");
        is(s.take(), false, "said once");

        // Drawing takes its time: a picture from the jump before may be on the screen only after the next one began.
        s.ask(40, true, 0);
        s.began();
        int before = s.turn();
        s.answered(1);
        s.ask(50, true, 2);
        s.began();
        s.frame(before);
        s.answered(3);
        is(s.take(), false, "drawn late, it is still the picture of the jump before");
        s.hold(10_000);
        is(s.late(11_499), false, "behind another view the time for a picture doesn't run");
        s.frame(s.turn());
        is(s.take(), true, "its own");

        // The latest wish wins, and only one is out.
        is(s.ask(1, true, 0), 1L, "first");
        is(s.ask(2, true, 1), -1L, "waits");
        is(s.ask(3, true, 2), -1L, "waits instead");
        is(s.target(), 3L, "the bar shows the wish");
        s.began();
        s.frame(s.turn());
        is(s.answered(3), 3L, "the second is never sent");
        is(s.take(), false, "the first one's picture doesn't count for it");
        s.began();
        s.answered(4);
        s.frame(s.turn());
        is(s.take(), true, "there");

        // Waiting for the picture, a new wish goes out at once.
        s.ask(5, true, 0);
        s.began();
        s.answered(1);
        is(s.ask(6, true, 2), 6L, "the player is free");

        // Given up before its answer: the next one is held until that came, and takes nothing from it.
        s.forget();
        is(s.open(), false, "nobody waits");
        is(s.owes(), true, "but the player still owes an answer");
        is(s.ask(60, true, 0), -1L, "held");
        is(s.ask(61, true, 1), -1L, "the latest wish still wins");
        s.began();
        s.frame(s.turn());
        is(s.answered(2), 61L, "the late answer lets it go");
        is(s.owes(), false, "nothing owed any more");
        is(s.take(), false, "neither that answer nor that picture is its own");
        is(s.own(s.turn()), false, "nor is an error of that picture");
        s.began();
        is(s.own(s.turn()), true, "its own begins here");
        s.answered(3);
        s.frame(s.turn());
        is(s.take(), true, "there");

        // Given up twice, the held one was never sent: one answer is owed, not two.
        s.ask(62, true, 0);
        s.forget();
        s.ask(63, true, 1);
        s.forget();
        is(s.answered(2), -1L, "the only answer, and nobody waits");
        is(s.ask(64, true, 3), 64L, "at once");
        s.answered(4);
        s.forget();
        is(s.owes(), false, "an answered one owes nothing");

        // Another player owes nothing.
        s.ask(65, true, 0);
        s.forget();
        s.reset();
        is(s.owes(), false, "forgotten with its player");

        // Late: five seconds without an answer, one and a half without a picture.
        s.ask(7, true, 0);
        is(s.late(4_999), false, "in time");
        is(s.late(5_000), true, "no answer");
        is(s.waitsForAnswer(), true, "and it knows which");
        s.began();
        s.answered(5_000);
        is(s.late(6_499), false, "in time");
        is(s.late(6_500), true, "no picture");
        is(s.waits(6_500), 6_500L, "waited in all");
        s.forget();

        // Another surface while a jump is out, and after its answer.
        s.ask(8, true, 0);
        s.began();
        s.frame(s.turn());
        is(s.renewed(1), -1L, "the answer first");
        is(s.answered(2), 8L, "then the same place once more");
        s.began();
        s.answered(3);
        is(s.renewed(4), 8L, "answered already: at once");
        s.frame(s.turn());
        s.answered(5);
        is(s.take(), false, "a picture that went to the old surface");
        s.forget();
        is(s.renewed(6), -1L, "nothing was asked for");

        // A song has no picture.
        s.ask(9, false, 0);
        s.began();
        s.answered(1);
        is(s.take(), true, "its answer is enough");

        // Whoever holds the surface: the context that goes takes along only what it was given.
        MediaSurface.Faces f = new MediaSurface.Faces();
        int first = f.open(1);
        is(f.take(), false, "not before the player is prepared");
        is(f.lost(), false, "the context went while it prepared: the surface stays");
        is(f.is(first), true, "the same one");
        f.prepared(0);
        is(f.take(), false, "an older player's word");
        f.prepared(1);
        is(f.take(), true, "taken");
        is(f.take(), false, "once");
        is(f.lost(), true, "now it goes along");
        is(f.is(first), false, "pictures of the old one are passed over");
        is(f.take(), true, "the new one is taken without a second preparing");
        int second = f.open(2);
        is(f.is(second) && !f.held(), true, "the next player has its own");
        f.close();
        is(f.is(second), false, "and nothing comes after it is gone");
        System.out.println("MediaSurfaceTest: " + checks + " checks");
    }
}
