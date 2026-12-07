package xyz.pocketui.app;

/**
 * The game's frame rate as a vote to Android's compositor (`Surface.setFrameRate`, API 30+, `core_pacing`). A 60 fps game
 * on a 120 Hz panel (Retroid Pocket 6, Odin 2 Portal, Odin 3, Thor) asks for its own rate with FIXED_SOURCE: Android may
 * then run the panel at 60 Hz (one refresh per core frame), or keep 120 Hz, where the player shows each frame for two
 * refreshes (`core_pacing::refreshes_per_frame`). Either way the player reads the rate the panel really runs at.
 * A panel without a mode of {@link #HIGH_REFRESH_HZ} or more (every 60 Hz handheld, the Mini V2) gets no vote at all: its
 * behaviour stays exactly as before 01.12.2026.
 */
final class FrameRate {
    private FrameRate() {}

    /** As `core_pacing::HIGH_REFRESH_HZ`: the panels this is for. */
    static final float HIGH_REFRESH_HZ = 80f;

    /** The rate to vote for, 0 for no vote: API 30+, a panel with a mode of {@link #HIGH_REFRESH_HZ} or more, a core rate
     *  the player itself accepts (10 to 240 fps). */
    static float vote(int sdk, float[] modeRates, float coreFps) {
        if (sdk < 30) return 0f;
        if (!(coreFps >= 10f && coreFps <= 240f)) return 0f;
        return fast(modeRates) ? coreFps : 0f;
    }

    /** The panel has a mode of {@link #HIGH_REFRESH_HZ} or more: the player reads its rate every second (`fastPanel`), whether
     *  or not a vote went through (the first one finds no surface when the game starts before its window). */
    static boolean fast(float[] modeRates) {
        float fastest = 0f;
        if (modeRates != null) for (float rate : modeRates) fastest = Math.max(fastest, rate);
        return fastest >= HIGH_REFRESH_HZ;
    }

    /** Why there is no vote, for the player's log line. */
    static String why(int sdk, float[] modeRates, float coreFps) {
        if (sdk < 30) return "Android " + sdk + " has no setFrameRate";
        if (!(coreFps >= 10f && coreFps <= 240f)) return "core rate " + coreFps;
        return "no panel mode of " + (int) HIGH_REFRESH_HZ + " Hz or more";
    }
}
