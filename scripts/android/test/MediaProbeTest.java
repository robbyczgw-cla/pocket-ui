package xyz.pocketui.app;

/** How large a small picture gets, what is believed of an answer, and a service that hangs. */
public final class MediaProbeTest {
    private static int checks;
    private static void is(Object got, Object want, String what) {
        checks++;
        if (!(want == null ? got == null : want.equals(got))) throw new AssertionError(what + ": " + got + ", not " + want);
    }
    private static String fit(int w, int h) {
        int[] to = MediaProbe.fit(w, h);
        return to == null ? null : to[0] + "x" + to[1];
    }

    public static void main(String[] args) {
        is(fit(1920, 1080), "320x180", "a still");
        is(fit(100, 50), "100x50", "never larger than it is");
        is(fit(8_000, 5_001), null, "over forty million pixels");
        is(fit(65_536, 65_536), null, "so many that their number turns negative");
        is(fit(-1, 10), null, "no picture at all");
        for (int[] size : new int[][] {{1000, 1500}, {3000, 3000}, {1, 40_000}, {4_000, 3}, {333, 777}, {5_000, 7_999}}) {
            int[] to = MediaProbe.fit(size[0], size[1]);
            is(to[0] > 0 && to[1] > 0 && to[0] <= 320 && to[1] <= 320 && to[0] * to[1] <= 57_600, true, size[0] + "x" + size[1]);
            int by = MediaProbe.sample(size[0], size[1], to);
            is(size[0] / by >= to[0] && size[1] / by >= to[1], true, "read no smaller than wanted");
        }
        is(MediaProbe.sample(1920, 1080, new int[] {320, 180}), 4, "a quarter is still large enough");

        is(MediaProbeClient.sound(2, 1, new byte[4]), true, "two pixels");
        is(MediaProbeClient.sound(2, 1, new byte[6]), false, "more than it says");
        is(MediaProbeClient.sound(320, 320, new byte[320 * 320 * 2]), false, "too many");
        is(MediaProbeClient.sound(-2, -1, new byte[4]), false, "a size that is none");
        is(MediaProbeClient.sound(2, 1, null), false, "nothing");

        MediaProbeClient.Gate gate = new MediaProbeClient.Gate();
        is(gate.enter(), true, "free");
        is(gate.enter(), false, "one at a time");
        long first = gate.connected();
        gate.leave(false);
        is(gate.enter(), true, "the next");
        gate.leave(true);
        is(gate.enter(), false, "it hangs: nobody asks");
        gate.died(first - 1);
        is(gate.enter(), false, "word of an older one's end");
        gate.died(first);
        is(gate.enter(), true, "gone for certain: a new one may come");
        System.out.println("MediaProbeTest: " + checks + " checks");
    }
}
