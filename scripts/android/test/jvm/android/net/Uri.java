package android.net;
public final class Uri {
    private final String value;
    private Uri(String s){value=s;}
    public static Uri parse(String s){return new Uri(s);}
    public String getScheme(){int i=value.indexOf(':');return i>0?value.substring(0,i):null;}
    public String getAuthority(){int i=value.indexOf("://");if(i<0)return null;int s=i+3,e=value.indexOf('/',s);return e<0?value.substring(s):value.substring(s,e);}
    public static String encode(String s,String allow){return s;}
    public static final class Builder {
        private String scheme,authority,path="";
        public Builder scheme(String s){scheme=s;return this;}
        public Builder authority(String s){authority=s;return this;}
        public Builder encodedPath(String s){path=s;return this;}
        public Uri build(){return new Uri(scheme+"://"+authority+path);}
    }
    public String toString(){return value;}
    public boolean equals(Object o){return o instanceof Uri&&value.equals(o.toString());}
    public int hashCode(){return value.hashCode();}
}
