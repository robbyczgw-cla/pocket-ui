package xyz.pocketui.app;

import java.util.Locale;

/**
 * Compact capability checks shared by Java helpers (PadWatch, PadChord, Orientation, DisplayGuard).
 * Mirrors `src/handheld_profile.rs` with zero Android dependencies so JVM tests exercise every rule directly.
 */
final class HandheldProfile {
    private HandheldProfile() {}

    private static String norm(String value) {
        return value == null ? "" : value.trim().toLowerCase(Locale.ROOT);
    }

    /** Panel within 5% of square (such as 720x720 or 1080x1080). */
    static boolean isSquarePanel(int w, int h) {
        int lo = Math.min(w, h), hi = Math.max(w, h);
        return lo > 0 && hi * 100L <= lo * 105L;
    }

    /** Handhelds whose dedicated front centre/menu key acts as a pause hotkey default (Retroid Pocket Classic, Anbernic RG Rotate). */
    static boolean hasCentrePauseKey(String manufacturer, String model, String device) {
        String combined = norm(manufacturer) + " " + norm(model) + " " + norm(device);
        boolean rgRotate = combined.contains("rg rotate") || combined.contains("rgrotate") || combined.contains("rg-rotate");
        boolean classic = combined.contains("pocket classic")
            || combined.contains("rp-classic")
            || combined.contains("rp classic")
            || combined.contains("rpclassic")
            || ((combined.contains("retroid") || combined.contains("moorechip")) && combined.contains("classic"));
        return rgRotate || classic;
    }

    /** Built-in dual-screen handhelds (mirrors `handheld_profile::HandheldCaps::from_android`). */
    static boolean isKnownDualScreen(String manufacturer, String model, String device) {
        String make = norm(manufacturer), mdl = norm(model), dev = norm(device);
        boolean retroidBrand = make.contains("retroid") || make.contains("moorechip") || mdl.contains("retroid") || dev.contains("retroid");
        return (retroidBrand && (mdl.contains("duo") || dev.contains("duo")))
            || (make.contains("ayn") && (mdl.contains("thor") || dev.contains("thor")))
            || (make.contains("ayaneo") && (mdl.contains("ds") || dev.contains("ds")))
            || (make.contains("anbernic") && (mdl.contains("rg ds") || mdl.contains("rgds") || mdl.contains("dds") || dev.contains("rgds")))
            || make.contains("onexsugar")
            || mdl.contains("sugar 1");
    }
}
