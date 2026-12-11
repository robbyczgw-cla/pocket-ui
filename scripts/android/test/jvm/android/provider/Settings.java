package android.provider;import android.content.ContentResolver;
public final class Settings {
    public static final String ACTION_MANAGE_UNKNOWN_APP_SOURCES="unknown-app";
    public static final class Secure {
        public static final String DEFAULT_INPUT_METHOD="default_input_method";
        public static String getString(ContentResolver r,String k){return "";}
    }
}
