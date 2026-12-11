package android.content;import android.net.Uri;
public final class ClipData {
    public static final class Item {
        private final Uri uri;
        public Item(Uri uri){this.uri=uri;}
        public Uri getUri(){return uri;}
    }
    private final Item item;
    private ClipData(Uri uri){this.item=new Item(uri);}
    public static ClipData newRawUri(CharSequence label,Uri uri){return new ClipData(uri);}
    public int getItemCount(){return 1;}
    public Item getItemAt(int index){return item;}
}
