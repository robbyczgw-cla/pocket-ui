package xyz.pocketui.app;

/** Android TV and Google TV (docs/ANDROID-TV.md): the handheld view's TV mode (src/tv_mode.rs: safe area, the remote's
 *  keys, held OK's sheet) and the player without touch controls. Android's television UI mode says it; the leanback
 *  feature is asked too, for boxes that start in another mode. */
final class Tv {
    private Tv() {}

    static boolean isTelevision(android.content.Context context) {
        try {
            android.app.UiModeManager ui = (android.app.UiModeManager) context.getSystemService(android.content.Context.UI_MODE_SERVICE);
            if (ui != null && ui.getCurrentModeType() == android.content.res.Configuration.UI_MODE_TYPE_TELEVISION) return true;
            android.content.pm.PackageManager pm = context.getPackageManager();
            return pm.hasSystemFeature(android.content.pm.PackageManager.FEATURE_LEANBACK) || pm.hasSystemFeature(android.content.pm.PackageManager.FEATURE_TELEVISION);
        } catch (RuntimeException e) {
            android.util.Log.w("PocketTv", "television: not read", e);
            return false;
        }
    }
}
