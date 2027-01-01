package android.app;
/** The Activity under PocketBase; the test's own view brings the UI thread and Android's answers. */
public abstract class NativeActivity extends Activity {
    public android.content.ComponentName startService(android.content.Intent intent){return null;}
    public boolean hasWindowFocus(){return true;}
    public android.content.SharedPreferences getSharedPreferences(String name,int mode){throw new UnsupportedOperationException("preferences");}
    protected void onActivityResult(int request,int result,android.content.Intent data){}
}
