package xyz.pocketui.app;

import android.app.PendingIntent;
import android.appwidget.AppWidgetManager;
import android.appwidget.AppWidgetProvider;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.os.Bundle;
import android.widget.RemoteViews;
import java.io.File;
import java.util.ArrayList;
import java.util.List;

/**
 * The home screen's Continue widget (docs/ANDROID-CONTINUE-WIDGET.md): the game Continue would start, in its case as the shelf
 * paints it, its name, its console and what a tap does. Small (2x2) or wide (4x2); with no game yet it says so and opens
 * pocket-ui. Drawn from the handheld view's list (ContinueFeed) whenever the view wrote a new one (`refresh`, from
 * HandheldActivity.continueChanged), when it is placed or resized, and after a restart (Android asks then).
 *
 * `refresh` also sets the app shortcuts (a long press on pocket-ui's icon: the same games, up to four) and asks the Quick
 * Settings tile (ContinueTile) to read the list again.
 */
public class ContinueWidget extends AppWidgetProvider {
    private static final String TAG = "PocketContinue";
    /** The play mark as text, never as the coloured emoji some phones draw for a bare U+25B6. */
    static final String PLAY = "\u25B6\uFE0E ";

    // The broadcast is exported (Android's launcher sends it), so the ids it brings are not trusted: every placed widget of
    // ours is drawn once, from one set of pictures, whatever and however many ids came (review 03.12.).
    @Override public void onUpdate(Context context, AppWidgetManager manager, int[] ids) {
        drawAll(context, manager, ContinueFeed.read(ContinueFeed.dir(context.getFilesDir())));
    }

    @Override public void onAppWidgetOptionsChanged(Context context, AppWidgetManager manager, int id, Bundle options) {
        drawAll(context, manager, ContinueFeed.read(ContinueFeed.dir(context.getFilesDir())));
    }

    /** The list changed: every placed widget, the shortcuts and the tile follow it. Any thread. */
    static void refresh(Context context) {
        ContinueFeed feed = ContinueFeed.read(ContinueFeed.dir(context.getFilesDir()));
        try { drawAll(context, AppWidgetManager.getInstance(context), feed); }
        catch (RuntimeException e) { android.util.Log.w(TAG, "widget not drawn", e); }
        shortcuts(context, feed);
    }

    private static void drawAll(Context context, AppWidgetManager manager, ContinueFeed feed) {
        int[] ids = manager.getAppWidgetIds(new ComponentName(context, ContinueWidget.class));
        if (ids == null || ids.length == 0) return;
        RemoteViews small = null, wide = null;
        for (int id : ids) {
            try {
                if (android.os.Build.VERSION.SDK_INT >= 31) {
                    // The launcher picks the layout for each size itself, without asking again (Android 12+).
                    if (small == null) { small = views(context, feed, false); wide = views(context, feed, true); }
                    java.util.Map<android.util.SizeF, RemoteViews> sizes = new java.util.HashMap<>();
                    sizes.put(new android.util.SizeF(100f, 100f), small);
                    sizes.put(new android.util.SizeF(ContinueFeed.WIDE_DP, 100f), wide);
                    manager.updateAppWidget(id, new RemoteViews(sizes));
                } else {
                    Bundle options = manager.getAppWidgetOptions(id);
                    int width = options == null ? 0 : options.getInt(AppWidgetManager.OPTION_APPWIDGET_MIN_WIDTH);
                    boolean isWide = width >= ContinueFeed.WIDE_DP;
                    if (isWide && wide == null) wide = views(context, feed, true);
                    if (!isWide && small == null) small = views(context, feed, false);
                    manager.updateAppWidget(id, isWide ? wide : small);
                }
            } catch (RuntimeException e) {
                // A picture too big for the launcher, a launcher gone: the widget keeps what it showed, the next list draws again.
                android.util.Log.w(TAG, "widget " + id + " not drawn", e);
            }
        }
    }

    static RemoteViews views(Context context, ContinueFeed feed, boolean wide) {
        ContinueFeed.Game game = feed.first();
        if (game == null) {
            RemoteViews v = new RemoteViews(context.getPackageName(), R.layout.continue_widget_empty);
            v.setTextViewText(R.id.continue_empty_title, context.getString(feed.kids ? R.string.continue_empty_kids : R.string.continue_empty_title));
            v.setOnClickPendingIntent(R.id.continue_root, openApp(context));
            return v;
        }
        RemoteViews v = new RemoteViews(context.getPackageName(), wide ? R.layout.continue_widget_wide : R.layout.continue_widget_small);
        Bitmap art = picture(feed.file(game.caseFile), wide ? 360 : 280);
        // The wide card centres its picture, so the ledge goes with the case into it (RG556 03.12.: the case sat at the
        // bottom of a tall card under an empty third).
        if (wide && art != null) art = onLedge(art);
        if (art != null) v.setImageViewBitmap(R.id.continue_case, art);
        else v.setImageViewResource(R.id.continue_case, R.mipmap.ic_launcher_foreground);
        v.setContentDescription(R.id.continue_case, game.name);
        v.setTextViewText(R.id.continue_title, game.name);
        String action = context.getString(actionText(game.action));
        if (wide) {
            v.setTextViewText(R.id.continue_eyebrow, context.getString(game.action == ContinueFeed.Action.CONTINUE ? R.string.continue_eyebrow : R.string.continue_eyebrow_last));
            v.setTextViewText(R.id.continue_console, game.systemName);
            v.setTextViewText(R.id.continue_action, PLAY + action);
        } else {
            String meta = game.systemName.isEmpty() ? action : action + " \u00B7 " + game.systemName;
            // A game that goes on where it was left says so in the label's amber, with the play mark (review 03.12.).
            boolean goesOn = game.action == ContinueFeed.Action.CONTINUE;
            v.setTextViewText(R.id.continue_meta, goesOn ? PLAY + meta : meta);
            v.setTextColor(R.id.continue_meta, goesOn ? 0xFFE8A849 : 0xFFC7B9A5);
        }
        v.setOnClickPendingIntent(R.id.continue_root, start(context, game));
        return v;
    }

    static int actionText(ContinueFeed.Action a) {
        return a == ContinueFeed.Action.CONTINUE ? R.string.continue_action_continue : a == ContinueFeed.Action.OPEN ? R.string.continue_action_open : R.string.continue_action_play;
    }

    /** A tap's start: ContinueStart checks the game against the list, then hands it to the view. Each game its own intent
     *  (its data names it), so a widget drawn for one game never starts another while a new picture is on its way (review
     *  03.12.: one request code for all, FLAG_UPDATE_CURRENT moved the old card's tap to the new game). */
    static Intent startIntent(Context context, ContinueFeed.Game game) {
        return new Intent(context, ContinueStart.class).setAction(ContinueFeed.ACTION)
            .setData(android.net.Uri.parse("pocketui-continue:" + ContinueFeed.shortcutId(game.path)))
            .putExtra(ContinueFeed.EXTRA_PATH, game.path)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_NO_ANIMATION);
    }

    /** The view, told which game to start (HandheldActivity.noteContinue): only ContinueStart sends it. */
    static Intent handheldIntent(Context context, String path) {
        return new Intent(context, HandheldActivity.class).setAction(ContinueFeed.ACTION).putExtra(ContinueFeed.EXTRA_PATH, path)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
    }

    static PendingIntent start(Context context, ContinueFeed.Game game) {
        return PendingIntent.getActivity(context, 100, startIntent(context, game), PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
    }

    /** pocket-ui as its icon opens it (the chosen view; the handheld view's task comes to the front as it is). */
    static Intent openIntent(Context context) {
        Intent open = context.getPackageManager().getLaunchIntentForPackage(context.getPackageName());
        if (open == null) open = new Intent(context, PocketActivity.class);
        return open.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
    }

    /** No game yet: pocket-ui opens. */
    static PendingIntent openApp(Context context) {
        return PendingIntent.getActivity(context, 99, openIntent(context), PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
    }

    /** The case standing on its ledge, as the 2x2 card's ledge looks (continue_ledge.xml): a lit top edge over the wood,
     *  a little wider than the case on both sides, in one picture with transparent room around. */
    static Bitmap onLedge(Bitmap c) {
        int over = Math.max(4, c.getWidth() / 14), ledge = Math.max(6, c.getHeight() / 32), gap = Math.max(1, ledge / 4);
        Bitmap out = Bitmap.createBitmap(c.getWidth() + 2 * over, c.getHeight() + ledge, Bitmap.Config.ARGB_8888);
        android.graphics.Canvas canvas = new android.graphics.Canvas(out);
        canvas.drawBitmap(c, over, 0, null);
        android.graphics.Paint paint = new android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG);
        float r = ledge / 3f, top = c.getHeight();
        paint.setColor(0xFF463426);
        canvas.drawRoundRect(new android.graphics.RectF(0, top, out.getWidth(), out.getHeight()), r, r, paint);
        paint.setColor(0xFF684F3C);
        canvas.drawRoundRect(new android.graphics.RectF(0, top, out.getWidth(), top + gap), r / 2, r / 2, paint);
        return out;
    }

    /** A picture no bigger than `max` on its longer side (a widget's pictures go to the launcher in one parcel). */
    static Bitmap picture(File file, int max) {
        if (file == null) return null;
        try {
            BitmapFactory.Options bounds = new BitmapFactory.Options();
            bounds.inJustDecodeBounds = true;
            BitmapFactory.decodeFile(file.getPath(), bounds);
            if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null;
            BitmapFactory.Options o = new BitmapFactory.Options();
            int longer = Math.max(bounds.outWidth, bounds.outHeight);
            while (longer / (o.inSampleSize == 0 ? 1 : o.inSampleSize) > max * 2) o.inSampleSize = Math.max(2, o.inSampleSize * 2);
            Bitmap b = BitmapFactory.decodeFile(file.getPath(), o);
            if (b == null) return null;
            longer = Math.max(b.getWidth(), b.getHeight());
            if (longer <= max) return b;
            float k = max / (float) longer;
            return Bitmap.createScaledBitmap(b, Math.max(1, Math.round(b.getWidth() * k)), Math.max(1, Math.round(b.getHeight() * k)), true);
        } catch (RuntimeException | OutOfMemoryError e) {
            android.util.Log.w(TAG, "picture not read: " + file.getName(), e);
            return null;
        }
    }

    /** The app shortcuts: the list's games, newest first (Android shows them on a long press on the icon); none for no
     *  games. What left the list goes first, with calls Android never makes wait: the dynamic ones are removed and a pinned
     *  one is disabled; in Kids Mode a pinned one also loses its game's name and picture (review 03.12.: a disabled pin still
     *  showed a grown-up's game). Setting the new ones may be made to wait (rate limit): then `SHORTCUTS_PENDING` asks the
     *  view to hand the list over again, changed or not. */
    static void shortcuts(Context context, ContinueFeed feed) {
        File pending = new File(feed.dir, "shortcuts-pending");
        try {
            android.content.pm.ShortcutManager sm = context.getSystemService(android.content.pm.ShortcutManager.class);
            if (sm == null) return;
            int max = Math.min(4, sm.getMaxShortcutCountPerActivity());
            List<String> ids = new ArrayList<>();
            for (int i = 0; i < feed.games.size() && ids.size() < max; i++) ids.add(ContinueFeed.shortcutId(feed.games.get(i).path));
            List<String> goneDynamic = new ArrayList<>(), gonePinned = new ArrayList<>();
            for (android.content.pm.ShortcutInfo s : sm.getDynamicShortcuts()) if (!ids.contains(s.getId())) goneDynamic.add(s.getId());
            List<String> plainNeeded = new ArrayList<>();
            String plainName = context.getString(R.string.continue_widget);
            for (android.content.pm.ShortcutInfo s : sm.getPinnedShortcuts()) {
                if (ids.contains(s.getId())) continue;
                if (s.isEnabled()) gonePinned.add(s.getId());
                // In Kids Mode every pin of a game not on the list loses its name and picture, a disabled one too (a recheck).
                if (feed.kids && !plainName.contentEquals(s.getShortLabel() == null ? "" : s.getShortLabel())) plainNeeded.add(s.getId());
            }
            if (!goneDynamic.isEmpty()) sm.removeDynamicShortcuts(goneDynamic);
            if (!gonePinned.isEmpty()) sm.disableShortcuts(gonePinned, context.getString(R.string.continue_shortcut_gone));
            if (!plainNeeded.isEmpty()) {
                if (sm.isRateLimitingActive()) {
                    if (!pending.exists()) new java.io.FileOutputStream(pending).close();
                } else {
                    List<android.content.pm.ShortcutInfo> plain = new ArrayList<>();
                    for (String id : plainNeeded) plain.add(new android.content.pm.ShortcutInfo.Builder(context, id).setShortLabel(context.getString(R.string.continue_widget))
                        .setLongLabel(context.getString(R.string.continue_widget)).setIcon(android.graphics.drawable.Icon.createWithResource(context, R.mipmap.ic_launcher)).build());
                    sm.updateShortcuts(plain);
                }
            }
            if (sm.isRateLimitingActive()) {
                android.util.Log.i(TAG, "shortcuts: Android asks to wait, next time");
                if (!pending.exists()) new java.io.FileOutputStream(pending).close();
                return;
            }
            List<android.content.pm.ShortcutInfo> list = new ArrayList<>();
            for (int i = 0; i < ids.size(); i++) {
                ContinueFeed.Game g = feed.games.get(i);
                Bitmap icon = picture(feed.file(g.iconFile), 192);
                android.content.pm.ShortcutInfo.Builder b = new android.content.pm.ShortcutInfo.Builder(context, ids.get(i))
                    .setShortLabel(g.name)
                    .setLongLabel(g.systemName.isEmpty() ? g.name : g.name + " \u00B7 " + g.systemName)
                    .setIntent(startIntent(context, g))
                    .setRank(i);
                b.setIcon(icon != null ? android.graphics.drawable.Icon.createWithAdaptiveBitmap(icon)
                    : android.graphics.drawable.Icon.createWithResource(context, R.mipmap.ic_launcher));
                list.add(b.build());
            }
            if (!sm.setDynamicShortcuts(list)) { if (!pending.exists()) new java.io.FileOutputStream(pending).close(); return; }
            // A pinned one of a game back on the list works again (its intent and picture came with the set above).
            if (!ids.isEmpty()) sm.enableShortcuts(ids);
            if (pending.exists() && !pending.delete()) android.util.Log.w(TAG, "shortcuts: pending note not removed");
        } catch (java.io.IOException | RuntimeException e) {
            android.util.Log.w(TAG, "shortcuts not set", e);
        }
    }
}
