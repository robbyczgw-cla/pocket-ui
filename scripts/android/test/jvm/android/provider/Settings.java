package android.provider;import android.content.ContentResolver;
public final class Settings {
    public static final String ACTION_MANAGE_UNKNOWN_APP_SOURCES="unknown-app";
    public static final class Global {
        public static final String BOOT_COUNT="boot_count";
        public static int getInt(ContentResolver r,String k,int d){return 7;}
    }
    public static final class Secure {
        public static final String DEFAULT_INPUT_METHOD="default_input_method";
        public static String getString(ContentResolver r,String k){return "";}
    }
}
