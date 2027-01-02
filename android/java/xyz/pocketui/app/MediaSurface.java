package xyz.pocketui.app;

import android.graphics.SurfaceTexture;
import android.opengl.GLSurfaceView;
import android.os.Handler;
import android.view.Surface;
import javax.microedition.khronos.egl.EGLConfig;
import javax.microedition.khronos.opengles.GL10;

/**
 * Where a film's pictures arrive: a surface for each player, taken to the screen by the drawing thread. The picture itself is
 * drawn by the native side (android/handheld/media_gl.rs).
 */
final class MediaSurface implements GLSurfaceView.Renderer, MediaCore.Screen {
    /**
     * One jump at a time, and the latest wish wins. A jump is over when the player answered the last one sent and, for a
     * film, a picture came since it was sent; the picture may come before the answer.
     */
    static final class Settle {
        private final long answerMs, frameMs;
        private long out = -1, next = -1, since, asked;
        private boolean video, begun, answered, seen, again;
        /** The player still owes the answer to a jump nobody waits for; {@code held}: the one that is out waits for that. */
        private boolean owed, held;
        private int turn;

        Settle(long answerMs, long frameMs) { this.answerMs = answerMs; this.frameMs = frameMs; }

        boolean open() { return out >= 0; }
        long target() { return next >= 0 ? next : out; }
        boolean waitsForAnswer() { return out >= 0 && !answered; }
        long waits(long now) { return out < 0 ? 0 : now - asked; }
        /** Nobody waits any more. An answer still to come is remembered, or it would pass for the one to the next jump. */
        void forget() {
            owed |= out >= 0 && !answered;
            out = next = -1;
            held = false;
        }
        /** Another player: this one owes nothing. */
        void reset() { out = next = -1; owed = held = false; }
        boolean owes() { return owed; }
        /** Whether a picture of that turn belongs to the jump that is out. */
        boolean own(int of) { return out < 0 || begun && of == turn; }

        /** The jump to send now, or -1: another one is still out. */
        long ask(long to, boolean video, long now) {
            this.video = video;
            if (out < 0) asked = now;
            if (out >= 0 && !answered) { next = to; return -1; }
            if (!owed) return send(to, now);
            send(to, now);
            held = true;
            return -1;
        }
        private long send(long to, long now) {
            out = to; next = -1; since = now;
            begun = answered = seen = again = false;
            return to;
        }
        /** The player jumps now: pictures from before don't count. */
        void began() { begun = true; seen = false; turn++; }
        /** The number of the jump that a picture arriving now comes from. */
        int turn() { return turn; }
        /** A picture that arrived in that turn is on the screen. */
        void frame(int of) { if (begun && of == turn) seen = true; }
        /** The time for the picture starts now. */
        void hold(long now) { since = now; }
        /** The answer to the one that is out. Another jump to send, or -1. */
        long answered(long now) {
            if (owed) {
                owed = false;
                if (!held) return -1;
                held = false;
                return send(next >= 0 ? next : out, now);
            }
            if (out < 0 || answered) return -1;
            if (next >= 0) return send(next, now);
            if (again) return send(out, now);
            answered = true;
            since = now;
            return -1;
        }
        /** Another surface: the picture asked for went to the old one. */
        long renewed(long now) {
            if (out < 0) return -1;
            if (!answered) { again = true; return -1; }
            return send(out, now);
        }
        /** Whether it just arrived; said once. */
        boolean take() {
            if (out < 0 || !answered || video && !seen) return false;
            forget();
            return true;
        }
        boolean late(long now) { return out >= 0 && now - since >= (answered ? frameMs : answerMs); }
    }

    /**
     * Which surface belongs to which player, and whether the drawing side holds it. A surface is taken to the drawing context
     * only once its player is prepared, so a context that goes before that takes nothing along.
     */
    static final class Faces {
        private int pg, sg;
        private boolean ready, held;
        int open(int pg) { this.pg = pg; ready = held = false; return ++sg; }
        void prepared(int pg) { if (pg == this.pg) ready = true; }
        /** Whether the drawing side takes it now. */
        boolean take() { return ready && !held && (held = true); }
        boolean held() { return held; }
        /** The drawing context is another one. True: the surface went with the old one. */
        boolean lost() {
            if (!held) return false;
            held = false;
            sg++;
            return true;
        }
        int player() { return pg; }
        boolean is(int sg) { return sg == this.sg; }
        void close() { ready = held = false; sg++; }
    }

    interface Draw {
        void made();
        int texture();
        void untexture(int name);
        /** {@code matrix} null: the picture is the one from before. False: it isn't on the screen. */
        boolean draw(int w, int h, float[] matrix, int filmW, int filmH);
        void still();
    }

    private final Faces faces = new Faces();
    private final GLSurfaceView view;
    private final Handler control;
    private final Draw draw;
    private MediaCore core;
    private SurfaceTexture picture;
    private Surface surface;
    private int name, pending, wide, high, viewW = 1, viewH = 1;
    private boolean stillAsked;
    /** The jump the last picture that arrived belongs to. */
    private int turn;
    /** Only on the drawing thread: a picture was taken over and isn't on the screen yet, whose it is and from which jump. */
    private boolean taken;
    private int takenPg, takenTurn;
    private final float[] matrix = new float[16];
    private final java.util.ArrayList<SurfaceTexture> old = new java.util.ArrayList<>();
    private int oldName;

    MediaSurface(GLSurfaceView view, Handler control, Draw draw) {
        this.view = view; this.control = control; this.draw = draw;
        view.setEGLContextClientVersion(3);
        view.setEGLConfigChooser(8, 8, 8, 0, 0, 0);
        view.setPreserveEGLContextOnPause(true);
        view.setRenderer(this);
        view.setRenderMode(GLSurfaceView.RENDERMODE_WHEN_DIRTY);
    }
    void use(MediaCore core) { this.core = core; }

    /** For the player's own thread: the surface its pictures go to now. */
    synchronized Surface current() { return surface; }

    @Override public synchronized void open(int pg) {
        put(faces.open(pg));
        wide = high = 0;
    }
    /** A new surface that no drawing context holds yet. */
    private void put(int sg) {
        away();
        picture = new SurfaceTexture(false);
        pending = 0;
        picture.setOnFrameAvailableListener(from -> arrived(sg), control);
        surface = new Surface(picture);
    }
    private void away() {
        if (surface != null) surface.release();
        if (picture != null) old.add(picture);
        surface = null;
        picture = null;
    }
    private void arrived(int sg) {
        synchronized (this) {
            if (!faces.is(sg)) return;
            pending++;
            turn = core.turn();
        }
        // That it arrived is not enough: the core hears of it when it was drawn.
        view.requestRender();
    }
    @Override public synchronized void prepared(int pg) { faces.prepared(pg); view.requestRender(); }
    @Override public synchronized void drop(int pg) {
        if (pg != faces.player()) return;
        faces.close();
        if (name != 0) oldName = name;
        name = 0;
        away();
        view.requestRender();
    }
    synchronized void size(int pg, int w, int h) { if (pg == faces.player() && w > 0 && h > 0) { wide = w; high = h; view.requestRender(); } }
    @Override public void still() {
        synchronized (this) { stillAsked = true; }
        view.requestRender();
    }
    @Override public void redraw() { view.requestRender(); }

    // ---- on the drawing thread ----

    @Override public void onSurfaceCreated(GL10 gl, EGLConfig config) {
        int lost = -1;
        taken = false;
        synchronized (this) {
            // The names of the old context mean nothing in this one.
            name = oldName = 0;
            if (faces.lost()) {
                lost = faces.player();
                put(faces.sg);
                // Its player is long prepared: the new one is taken with the next picture.
            }
        }
        draw.made();
        final int pg = lost;
        if (pg >= 0) control.post(() -> core.surface(pg));
    }
    @Override public void onSurfaceChanged(GL10 gl, int w, int h) { viewW = w; viewH = h; }

    @Override public void onDrawFrame(GL10 gl) {
        float[] fresh = null;
        boolean still;
        int w, h;
        synchronized (this) {
            for (SurfaceTexture t : old) t.release();
            old.clear();
            if (oldName != 0) { draw.untexture(oldName); oldName = 0; }
            try {
                if (faces.take()) {
                    if (name != 0) draw.untexture(name);
                    name = draw.texture();
                    if (name == 0) throw new IllegalStateException("no texture");
                    picture.attachToGLContext(name);
                }
                if (faces.held() && pending > 0) {
                    for (; pending > 0; pending--) picture.updateTexImage();
                    picture.getTransformMatrix(matrix);
                    fresh = matrix;
                    taken = true;
                    takenPg = faces.player();
                    takenTurn = turn;
                }
            } catch (RuntimeException e) {
                android.util.Log.w("PocketMedia", "picture: not taken", e);
                pending = 0;
                taken = false;
                blind(faces.player(), turn);
            }
            still = stillAsked;
            stillAsked = false;
            w = wide; h = high;
        }
        boolean shown = draw.draw(viewW, viewH, fresh, w, h);
        // Without the film's size nothing was drawn of it yet; the size asks for another round.
        if (taken && (!shown || w > 0 && h > 0)) {
            taken = false;
            final int pg = takenPg, of = takenTurn;
            if (shown) control.post(() -> core.frame(pg, of)); else blind(pg, of);
        }
        if (still) {
            draw.still();
            control.post(() -> core.stilled());
        }
    }
    private void blind(int pg, int turn) { control.post(() -> core.blind(pg, turn)); }
}
