package android.content.pm;
public abstract class PackageManager {
    public static final int GET_SIGNING_CERTIFICATES=1,GET_SIGNATURES=2,PERMISSION_GRANTED=0,PERMISSION_DENIED=-1;
    public static class NameNotFoundException extends Exception { public NameNotFoundException(String name){super(name);} }
    public abstract PackageInfo getPackageInfo(String name,int flags);
    public PackageInfo getPackageArchiveInfo(String path,int flags){throw new UnsupportedOperationException("APK parser runtime");}
    public boolean canRequestPackageInstalls(){return true;}
    public abstract PackageInstaller getPackageInstaller();
    public ResolveInfo resolveActivity(android.content.Intent intent,int flags){return null;}
    public android.content.Intent getLaunchIntentForPackage(String name){return null;}
    public ApplicationInfo getApplicationInfo(String packageName,int flags)throws NameNotFoundException{throw new NameNotFoundException(packageName);}
    public CharSequence getApplicationLabel(ApplicationInfo info){return info==null?"":info.packageName;}
    public int checkPermission(String permName,String pkgName){return PERMISSION_DENIED;}
}
