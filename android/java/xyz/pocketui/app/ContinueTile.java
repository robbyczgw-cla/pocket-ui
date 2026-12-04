package xyz.pocketui.app;

import android.content.Intent;
import android.service.quicksettings.Tile;
import android.service.quicksettings.TileService;

/**
 * The Quick Settings tile "Continue" (docs/ANDROID-CONTINUE-WIDGET.md): one tap from the pulled-down shade starts the game
 * Continue would start (ContinueFeed's first), as the widget does. Its line under the name says which game, except while the
 * device is locked: the shade over the lock screen never names a game, and a tap asks to unlock first. With no game it is
 * off and opens pocket-ui.
 */
public class ContinueTile extends TileService {
    /** The game the tile shows: a tap starts that one, also when a new list came since (review 03.12.). */
    private volatile String shown;

    @Override public void onStartListening() {
        Tile tile = getQsTile();
        if (tile == null) return;
        ContinueFeed.Game game = ContinueFeed.read(ContinueFeed.dir(getFilesDir())).first();
        shown = game == null ? null : game.path;
        tile.setLabel(getString(R.string.continue_tile));
        tile.setState(game == null ? Tile.STATE_INACTIVE : Tile.STATE_ACTIVE);
        if (android.os.Build.VERSION.SDK_INT >= 29) {
            tile.setSubtitle(game == null ? getString(R.string.continue_empty_title) : isLocked() ? getString(R.string.continue_tile_locked) : game.name);
        }
        tile.updateTile();
    }

    /** The shade closed: no game's name waits in the tile for the next time it opens, maybe over the lock screen. */
    @Override public void onStopListening() {
        Tile tile = getQsTile();
        if (tile == null || android.os.Build.VERSION.SDK_INT < 29) return;
        tile.setSubtitle(null);
        tile.updateTile();
    }

    @Override public void onClick() {
        if (isLocked()) unlockAndRun(this::open);
        else open();
    }

    private void open() {
        ContinueFeed feed = ContinueFeed.read(ContinueFeed.dir(getFilesDir()));
        // The game the tile showed; gone from the list since (Kids Mode, hidden): pocket-ui opens instead of another game.
        ContinueFeed.Game game = shown == null ? feed.first() : null;
        for (ContinueFeed.Game g : feed.games) if (g.path.equals(shown)) game = g;
        Intent intent;
        if (game != null) {
            intent = ContinueWidget.startIntent(this, game);
        } else {
            intent = ContinueWidget.openIntent(this);
        }
        try {
            if (android.os.Build.VERSION.SDK_INT >= 34) {
                // Android 14 takes only a PendingIntent here (the Intent form throws).
                startActivityAndCollapse(android.app.PendingIntent.getActivity(this, 98, intent, android.app.PendingIntent.FLAG_UPDATE_CURRENT | android.app.PendingIntent.FLAG_IMMUTABLE));
            } else {
                startActivityAndCollapse(intent);
            }
        } catch (RuntimeException e) {
            android.util.Log.w("PocketContinue", "tile: not opened", e);
        }
    }
}
