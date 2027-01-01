package android.content;import java.util.*;import android.net.Uri;
public class Intent {
    public static final String ACTION_MAIN="android.intent.action.MAIN",ACTION_VIEW="android.intent.action.VIEW",EXTRA_INTENT="intent";
    public static final int FLAG_ACTIVITY_NEW_TASK=0x10000000,FLAG_ACTIVITY_NO_ANIMATION=0x00010000,FLAG_ACTIVITY_CLEAR_TOP=0x04000000,FLAG_ACTIVITY_CLEAR_TASK=0x00008000,FLAG_GRANT_READ_URI_PERMISSION=0x00000001,FLAG_GRANT_PREFIX_URI_PERMISSION=0x00000080;
    private String action,type;private Uri data;private ComponentName component;private ClipData clipData;private int flags;
    private final Map<String,Object> extras=new HashMap<>();
    public Intent(){}
    public Intent(String a){this.action=a;}
    public Intent(Context c,Class<?> t){}
    public Intent(String a,Uri u){this.action=a;this.data=u;}
    public Intent addFlags(int n){this.flags|=n;return this;}
    public int getFlags(){return flags;}
    public Intent setFlags(int n){this.flags=n;return this;}
    public Intent setAction(String s){this.action=s;return this;}
    public String getAction(){return action;}
    public Intent setClassName(String pkg,String cls){this.component=new ComponentName(pkg,cls);return this;}
    public ComponentName getComponent(){return component;}
    public Intent setDataAndType(Uri u,String t){this.data=u;this.type=t;return this;}
    public Uri getData(){return data;}
    public String getType(){return type;}
    public void setClipData(ClipData c){this.clipData=c;}
    public ClipData getClipData(){return clipData;}
    public Intent putExtra(String k,int v){extras.put(k,v);return this;}
    public Intent putExtra(String k,String v){extras.put(k,v);return this;}
    public Intent putExtra(String k,boolean v){extras.put(k,v);return this;}
    public int getIntExtra(String k,int d){Object v=extras.get(k);return v instanceof Integer?(Integer)v:d;}
    public String getStringExtra(String k){Object v=extras.get(k);return v instanceof String?(String)v:null;}
    public boolean getBooleanExtra(String k,boolean d){return d;}
    @SuppressWarnings("unchecked")public <T>T getParcelableExtra(String k){return (T)extras.get(k);}
}
