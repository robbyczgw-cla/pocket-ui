package android.os;
/** Android's one UI thread: what is posted runs there, one after the other. */
public class Handler {
    public static final java.util.concurrent.ScheduledExecutorService UI=java.util.concurrent.Executors.newSingleThreadScheduledExecutor(r->{Thread t=new Thread(r,"main-ui");t.setDaemon(true);return t;});
    public Handler(Looper looper){}
    public final boolean post(Runnable r){UI.execute(r);return true;}
    public final boolean postDelayed(Runnable r,long ms){UI.schedule(r,ms,java.util.concurrent.TimeUnit.MILLISECONDS);return true;}
}
