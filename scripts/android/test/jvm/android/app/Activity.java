package android.app;import android.content.*;
public abstract class Activity extends Context {public android.view.Window getWindow(){return new android.view.Window();}public Intent getIntent(){return new Intent();}public void runOnUiThread(Runnable r){r.run();}public void startActivityForResult(Intent i,int request){throw new UnsupportedOperationException("Activity runtime");}}
