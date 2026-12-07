package xyz.pocketui.app;

/**
 * The game's frame-rate vote (FrameRate). Runs on the JVM: javac -d out android/java/xyz/pocketui/app/FrameRate.java
 * scripts/android/test/FrameRateTest.java && java -cp out xyz.pocketui.app.FrameRateTest
 */
public final class FrameRateTest {
    static void require(boolean value, String message) { if (!value) throw new AssertionError(message); }

    public static void main(String[] args) {
        float[] sixty = {60f}, miniV2 = {60f, 59.94f}, pal = {50f, 60f}, rp6 = {60f, 90f, 120f}, odin3 = {60f, 120f}, phone144 = {60f, 90f, 120f, 144f};
        // 60 Hz handhelds (the Mini V2, a panel with a 50 Hz mode): never a vote, the player's behaviour stays as it was.
        for (float[] panel : new float[][]{sixty, miniV2, pal, {75f}, {}, null}) {
            for (int sdk : new int[]{26, 29, 30, 33, 35, 36}) {
                for (float core : new float[]{60f, 60.0988f, 59.7275f, 50.007f, 30f}) {
                    require(FrameRate.vote(sdk, panel, core) == 0f, "no vote on a panel below 80 Hz");
                }
            }
        }
        // Fast panels on Android 11+: the core's own rate, exactly.
        for (float[] panel : new float[][]{rp6, odin3, phone144}) {
            for (float core : new float[]{60f, 60.0988f, 59.7275f, 59.94f, 50.007f, 30f}) {
                require(FrameRate.vote(30, panel, core) == core && FrameRate.vote(35, panel, core) == core, "vote " + core);
            }
            // Android 10 and older have no setFrameRate; a broken core rate votes nothing.
            require(FrameRate.vote(29, panel, 60f) == 0f, "Android 10 has no vote");
            for (float core : new float[]{0f, -1f, 5f, 500f, Float.NaN, Float.POSITIVE_INFINITY}) {
                require(FrameRate.vote(35, panel, core) == 0f, "no vote for core rate " + core);
            }
        }
        require(FrameRate.why(29, rp6, 60f).contains("setFrameRate") && FrameRate.why(35, sixty, 60f).contains("80 Hz"), "reasons");
        // Fast panel or not, whatever the vote (the player's one-second rate reading).
        require(FrameRate.fast(rp6) && !FrameRate.fast(sixty) && !FrameRate.fast(null) && !FrameRate.fast(new float[0]), "fast panels");
        System.out.println("FrameRateTest ok");
    }
}
