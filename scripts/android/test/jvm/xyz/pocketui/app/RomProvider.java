package xyz.pocketui.app;import android.content.Context;import android.net.Uri;import java.io.File;
public final class RomProvider {
    static String authority(Context context){return context.getPackageName()+".roms";}
    static Uri uriOf(Context context,File file){return Uri.parse("content://"+authority(context)+file.getAbsolutePath().replace(" ","%20"));}
}
