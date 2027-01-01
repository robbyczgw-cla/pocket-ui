package xyz.pocketui.app;

import android.media.AudioAttributes;
import android.media.MediaPlayer;
import android.media.TimedText;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.ParcelFileDescriptor;
import android.os.SystemClock;
import java.util.concurrent.atomic.AtomicLong;

/**
 * One title in Android's own player, with a thread of its own for every call from its making to its release: any of them can
 * hang in a decoder, and then only this thread does. Answers go to the control thread with the number the player was made with.
 */
final class MediaPlayerLoop implements MediaCore.Player {
    /** How many players may be there at once, the ones that still end counted in. */
    static final class Room {
        private final int most, stuck;
        private int here, leaving;
        Room(int most, int stuck) { this.most = most; this.stuck = stuck; }
        synchronized boolean enter() {
            if (here >= most || leaving >= stuck) return false;
            here++;
            return true;
        }
        synchronized void leaves() { leaving++; }
        synchronized void left() { leaving--; here--; }
    }

    private static final Room ROOM = new Room(3, 2);
    private static final long POLL_MS = 500;

    private final MediaSurface screen;
    private final Handler control, loop;
    private final HandlerThread thread;
    private final MediaCore core;
    private final int pg;
    private final AtomicLong permits;
    private final boolean video;
    private final int audio;
    private ParcelFileDescriptor file;
    private final long offset, length;
    // Only on the loop.
    private MediaPlayer player;
    private boolean ready, broken;
    private int text = -1;

    /** Null when too many are still ending. */
    static MediaPlayerLoop make(MediaCore core, MediaSurface screen, Handler control, int pg, MediaBridge.Title title, int audio, AtomicLong permits) {
        if (!ROOM.enter()) return null;
        try {
            return new MediaPlayerLoop(core, screen, control, pg, title, audio, permits);
        } catch (java.io.IOException e) {
            ROOM.leaves();
            ROOM.left();
            android.util.Log.w("PocketMedia", "player: no file");
            return null;
        }
    }

    private MediaPlayerLoop(MediaCore core, MediaSurface screen, Handler control, int pg, MediaBridge.Title title, int audio, AtomicLong permits) throws java.io.IOException {
        this.core = core; this.screen = screen; this.control = control; this.pg = pg; this.audio = audio; this.permits = permits;
        video = title.video;
        file = title.file.fd.dup();
        offset = title.file.offset;
        length = title.file.length;
        thread = new HandlerThread("media-player-" + pg);
        thread.start();
        loop = new Handler(thread.getLooper());
    }

    private interface Call { void run() throws Exception; }
    /** On the loop, while the player is prepared and nothing went wrong. */
    private void call(Call what) {
        loop.post(() -> {
            if (!ready || broken || player == null) return;
            try { what.run(); } catch (Exception e) { broke("call", e); }
        });
    }
    private void broke(String at, Exception e) {
        if (broken) return;
        broken = true;
        android.util.Log.w("PocketMedia", "player " + pg + ": " + at + (e == null ? "" : ": " + e.getClass().getSimpleName()));
        control.post(() -> core.failed(pg, "Playback"));
    }

    @Override public void prepare() {
        loop.post(() -> {
            try {
                player = new MediaPlayer();
                player.setAudioAttributes(new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(video ? AudioAttributes.CONTENT_TYPE_MOVIE : AudioAttributes.CONTENT_TYPE_MUSIC).build());
                player.setOnPreparedListener(p -> prepared());
                player.setOnVideoSizeChangedListener((p, w, h) -> control.post(() -> screen.size(pg, w, h)));
                player.setOnSeekCompleteListener(p -> {
                    if (broken || !ready) return;
                    long at = p.getCurrentPosition(), ns = System.nanoTime();
                    control.post(() -> core.sought(pg, at, ns));
                });
                // After an error Android may say that the title is over as well. It isn't.
                player.setOnErrorListener((p, what, extra) -> { broke("error " + what + "/" + extra, null); return true; });
                player.setOnCompletionListener(p -> { if (!broken) control.post(() -> core.ended(pg)); });
                player.setOnInfoListener((p, what, extra) -> {
                    if (what == 804) control.post(() -> core.silent(pg)); // MEDIA_INFO_AUDIO_NOT_PLAYING
                    return false;
                });
                player.setOnTimedTextListener((p, said) -> words(said));
                player.setDataSource(file.getFileDescriptor(), offset, length);
                shut();
                if (video) player.setSurface(screen.current());
                player.prepareAsync();
            } catch (Exception e) { broke("prepare", e); }
        });
    }

    private void prepared() {
        if (broken) return;
        ready = true;
        try {
            StringBuilder tracks = new StringBuilder();
            MediaPlayer.TrackInfo[] all = player.getTrackInfo();
            for (int i = 0; i < all.length; i++) {
                int type = all[i].getTrackType();
                char kind = type == MediaPlayer.TrackInfo.MEDIA_TRACK_TYPE_AUDIO ? 'a' : type == MediaPlayer.TrackInfo.MEDIA_TRACK_TYPE_TIMEDTEXT ? 't' : 0;
                if (kind == 0) continue;
                String lang = all[i].getLanguage();
                tracks.append(kind).append('\t').append(i).append('\t').append(lang == null || lang.equals("und") ? "" : lang.replaceAll("[\\t\\n|]", "")).append('\n');
                if (kind == 'a' && i == audio) player.selectTrack(i);
            }
            int chosen = player.getSelectedTrack(MediaPlayer.TrackInfo.MEDIA_TRACK_TYPE_AUDIO);
            long length = player.getDuration();
            int w = player.getVideoWidth(), h = player.getVideoHeight();
            control.post(() -> {
                screen.size(pg, w, h);
                core.prepared(pg, length, tracks.toString(), chosen);
            });
        } catch (RuntimeException e) { broke("prepared", e); }
    }

    private final Runnable poll = new Runnable() { @Override public void run() {
        if (broken || player == null) return;
        try {
            long at = player.getCurrentPosition(), ns = System.nanoTime();
            control.post(() -> core.position(pg, at, ns));
            loop.postDelayed(this, POLL_MS);
        } catch (RuntimeException e) { broke("position", e); }
    } };

    @Override public void start(long permit) {
        call(() -> {
            // Asked again right here: between the order and this moment a call may have come in or the headphones gone.
            if (permits.get() != permit) return;
            player.start();
            long at = player.getCurrentPosition(), ns = System.nanoTime();
            control.post(() -> core.started(pg, at, ns));
            loop.removeCallbacks(poll);
            loop.postDelayed(poll, POLL_MS);
        });
    }
    @Override public void pause() {
        call(() -> {
            loop.removeCallbacks(poll);
            if (player.isPlaying()) player.pause();
            long at = player.getCurrentPosition(), ns = System.nanoTime();
            control.post(() -> core.paused(pg, at, ns));
        });
    }
    @Override public void seek(long ms) {
        call(() -> {
            control.post(() -> core.seeking(pg));
            player.seekTo(ms, MediaPlayer.SEEK_CLOSEST);
        });
    }
    @Override public void surface() { call(() -> player.setSurface(screen.current())); }
    @Override public void volume(float of) { call(() -> player.setVolume(of, of)); }
    @Override public void text(int track) {
        call(() -> {
            if (text >= 0) player.deselectTrack(text);
            text = track;
            if (track >= 0) player.selectTrack(track);
        });
    }
    private void words(TimedText said) {
        String now = said == null || said.getText() == null ? "" : said.getText();
        control.post(() -> core.words(pg, now));
    }
    @Override public void release() {
        ROOM.leaves();
        loop.post(() -> {
            broken = true;
            loop.removeCallbacksAndMessages(null);
            shut();
            try { if (player != null) player.release(); } catch (RuntimeException e) {
                // Whether it is silent now nobody knows, so nobody is told that it is.
                android.util.Log.w("PocketMedia", "player " + pg + ": not released");
                return;
            }
            player = null;
            ROOM.left();
            control.post(() -> core.released(pg));
            thread.quit();
        });
    }
    private void shut() {
        if (file == null) return;
        try { file.close(); } catch (java.io.IOException ignored) { }
        file = null;
    }
}
