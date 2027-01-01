package xyz.pocketui.app;

import android.app.Activity;
import android.app.ActivityManager;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.os.Build;
import android.os.PowerManager;
import android.os.StatFs;
import android.util.DisplayMetrics;
import android.view.InputDevice;

import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.text.SimpleDateFormat;
import java.util.ArrayList;
import java.util.Date;
import java.util.HashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.TimeZone;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

/**
 * Settings → Report a problem: what Android knows (device, screen, controllers, the app's own log) and the two ways the
 * text leaves the app, the share sheet and the clipboard. The text itself is written and cleaned in Rust
 * (`pocket_ui::report_phone`); nothing here sends anything anywhere, and neither the phone's name nor a controller's name
 * is read.
 */
final class ReportSupport {
    private static final String TAG = "PocketMvp";
    /** The lines asked from logcat: a few runs of the app and the player. */
    private static final int LOG_LINES = 6000;
    private static final long LOG_WAIT_MS = 6000;
    /** Markers framing Android 11+ historical process exits inside `log(Activity)` for `report_phone`. */
    static final String EXITS_BEGIN = "--- pocket-ui:exits ---";
    static final String EXITS_END = "--- pocket-ui:exits-end ---";
    private static final int MAX_EXITS = 6;
    private static final int MAX_ANR_TRACES = 2;
    /** Hard upper bound on bytes read from an ANR trace stream (avoids loading multi-MB dumps). */
    static final int TRACE_MAX_BYTES = 64 * 1024;
    static final int TRACE_MAX_LINES = 40;
    private static final int TRACE_MAIN_MAX_LINES = 28;
    private static final int TRACE_EXTRA_MAX_LINES = 12;
    private static final int TRACE_FALLBACK_MAX_LINES = 15;
    private static final int DESC_MAX_CHARS = 240;
    private static final int TRACE_LINE_MAX_CHARS = 240;

    private ReportSupport() {}

    private static void put(StringBuilder b, String key, String value) {
        b.append(key).append('=').append(value == null ? "" : value.replace('\n', ' ')).append('\n');
    }

    /** `key=value` lines of the device, for `report_phone::device_value`. */
    @SuppressWarnings("deprecation")
    static String device(Activity a) {
        StringBuilder b = new StringBuilder();
        SimpleDateFormat utc = new SimpleDateFormat("yyyy-MM-dd HH:mm 'UTC'", Locale.US);
        utc.setTimeZone(TimeZone.getTimeZone("UTC"));
        put(b, "time", utc.format(new Date()));
        try {
            PackageInfo info = a.getPackageManager().getPackageInfo(a.getPackageName(), 0);
            put(b, "app", info.versionName);
            put(b, "build", Long.toString(Build.VERSION.SDK_INT >= 28 ? info.getLongVersionCode() : info.versionCode));
        } catch (Exception e) {
            android.util.Log.w(TAG, "report: no package info", e);
        }
        put(b, "package", a.getPackageName());
        put(b, "channel", UpdateInstaller.channel(a).startsWith("https://pocketui.xyz/") ? "pocketui.xyz" : "custom (a test channel)");
        put(b, "manufacturer", Build.MANUFACTURER);
        put(b, "model", Build.MODEL);
        put(b, "device", Build.DEVICE);
        put(b, "release", Build.VERSION.RELEASE);
        put(b, "sdk", Integer.toString(Build.VERSION.SDK_INT));
        put(b, "abi", Build.SUPPORTED_ABIS.length > 0 ? Build.SUPPORTED_ABIS[0] : "");
        DisplayMetrics dm = a.getResources().getDisplayMetrics();
        put(b, "screen", dm.widthPixels + "x" + dm.heightPixels);
        put(b, "dpi", Integer.toString(dm.densityDpi));
        try {
            float hz = Build.VERSION.SDK_INT >= 30 && a.getDisplay() != null ? a.getDisplay().getRefreshRate() : a.getWindowManager().getDefaultDisplay().getRefreshRate();
            put(b, "refresh", String.format(Locale.US, "%.0f", hz));
        } catch (Exception e) {
            android.util.Log.w(TAG, "report: no refresh rate", e);
        }
        put(b, "fontscale", String.format(Locale.US, "%.2f", a.getResources().getConfiguration().fontScale));
        // Game controllers by their USB ids only: a Bluetooth pad can carry its owner's name.
        List<String> pads = new ArrayList<>();
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice d = InputDevice.getDevice(id);
            if (d == null || d.isVirtual()) continue;
            int s = d.getSources();
            if ((s & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD || (s & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK) {
                pads.add(String.format(Locale.US, "0x%04x:0x%04x", d.getVendorId(), d.getProductId()));
            }
        }
        put(b, "gamepads", pads.isEmpty() ? "" : pads.size() + " (" + String.join(", ", pads) + ")");
        PowerManager pm = (PowerManager) a.getSystemService(Context.POWER_SERVICE);
        put(b, "batterysaver", pm != null && pm.isPowerSaveMode() ? "on" : "off");
        try {
            put(b, "free", String.format(Locale.US, "%.1f GB", new StatFs(a.getFilesDir().getAbsolutePath()).getAvailableBytes() / 1e9));
        } catch (Exception e) {
            android.util.Log.w(TAG, "report: no free space", e);
        }
        return b.toString();
    }

    /**
     * The end of this app's own log, from logcat: the first line names the two processes (`main=<pid> player=<pid>`), the
     * rest are logcat's `threadtime` lines. Kept: what the app and its player wrote (tag PocketMvp), warnings and errors of
     * those two processes, and a crash trace that names this package. Everything else logcat may show on a phone that
     * lets apps read the whole log is dropped here, before it reaches the text.
     */
    static String log(Activity a) {
        int main = android.os.Process.myPid();
        int uid = android.os.Process.myUid();
        int player = -1;
        ActivityManager am = (ActivityManager) a.getSystemService(Context.ACTIVITY_SERVICE);
        if (am != null) {
            List<ActivityManager.RunningAppProcessInfo> running = am.getRunningAppProcesses();
            if (running != null) {
                for (ActivityManager.RunningAppProcessInfo p : running) {
                    if (p.uid == uid && p.processName != null && p.processName.endsWith(":player")) player = p.pid;
                }
            }
        }
        List<String> raw = new ArrayList<>();
        // Android extras (docs/ANDROID-EXTRAS.md): with Shizuku or root the whole system log, so an emulator app's lines are
        // in it too; only that app's warnings, errors and crash are kept of it (below).
        String whole = Extras.logcat(a, LOG_LINES);
        if (whole != null) java.util.Collections.addAll(raw, whole.split("\n"));
        Process process = null;
        if (whole == null) try {
            process = new ProcessBuilder("logcat", "-d", "-t", Integer.toString(LOG_LINES), "-v", "threadtime").redirectErrorStream(true).start();
            final Process watched = process;
            Thread watchdog = new Thread(() -> {
                try { Thread.sleep(LOG_WAIT_MS); } catch (InterruptedException e) { return; }
                watched.destroy();
            }, "report-logcat-watchdog");
            watchdog.setDaemon(true);
            watchdog.start();
            try (BufferedReader in = new BufferedReader(new InputStreamReader(process.getInputStream(), StandardCharsets.UTF_8))) {
                String line;
                while ((line = in.readLine()) != null) raw.add(line);
            }
            watchdog.interrupt();
        } catch (Exception e) {
            android.util.Log.w(TAG, "report: logcat failed", e);
        } finally {
            if (process != null) process.destroy();
        }
        StringBuilder out = new StringBuilder("main=" + main + " player=" + player + "\n");
        // A crash trace is a group of AndroidRuntime lines of one process; it counts when a line names this package.
        Map<String, Boolean> ours = new HashMap<>();
        // The emulator apps' processes, from Android's "Start proc <pid>:<package>/" lines (only in the whole log).
        java.util.Set<String> emulators = new java.util.HashSet<>();
        for (String line : raw) {
            String[] f = fields(line);
            if (f != null && f[3].equals("AndroidRuntime") && line.contains(a.getPackageName())) ours.put(f[0], true);
            int at = line.indexOf("Start proc ");
            if (whole != null && at >= 0) {
                String[] proc = line.substring(at + 11).split("[:/ ]", 3);
                if (proc.length >= 2 && EmulatorKeys.watched(proc[1])) emulators.add(proc[0]);
            }
        }
        for (String line : raw) {
            String[] f = fields(line);
            if (f != null && f[3].equals("AndroidRuntime") && emulators.contains(f[0])) ours.put(f[0], true);
        }
        for (String line : raw) {
            String[] f = fields(line);
            if (f == null) continue;
            boolean mine = f[0].equals(Integer.toString(main)) || f[0].equals(Integer.toString(player)) || emulators.contains(f[0]);
            // The Handheld view's own lines (its launches and returns, `app_android`) as well as the Mobile view's and the player's.
            boolean written = f[3].equals(TAG) || f[3].equals("PocketHandheld");
            boolean trouble = f[2].equals("W") || f[2].equals("E") || f[2].equals("F");
            boolean crash = f[3].equals("AndroidRuntime") && ours.containsKey(f[0]);
            if (written || (mine && trouble) || crash) out.append(line).append('\n');
        }
        if (Build.VERSION.SDK_INT >= 30 && am != null) {
            Api30.appendExits(a.getPackageName(), am, out);
        }
        return out.toString();
    }

    /** Android 11+ (API 30) process exit history, isolated so API 26-29 never resolves `ApplicationExitInfo`. */
    private static final class Api30 {
        private Api30() {}

        static void appendExits(String pkg, ActivityManager am, StringBuilder out) {
            List<android.app.ApplicationExitInfo> exits;
            try {
                exits = am.getHistoricalProcessExitReasons(pkg, 0, MAX_EXITS);
            } catch (Exception e) {
                android.util.Log.w(TAG, "report: exit info unavailable", e);
                return;
            }
            out.append(EXITS_BEGIN).append('\n');
            if (exits != null) {
                int anrTraces = 0;
                for (android.app.ApplicationExitInfo info : exits) {
                    if (info == null) continue;
                    String proc = info.getProcessName();
                    if (pkg != null && !pkg.isEmpty() && proc != null && !proc.equals(pkg) && !proc.startsWith(pkg + ":")) {
                        continue;
                    }
                    int reason = info.getReason();
                    out.append(formatExitLine(info.getTimestamp(), proc, pkg, info.getPid(), reason, info.getStatus(), info.getDescription())).append('\n');
                    if (reason == android.app.ApplicationExitInfo.REASON_ANR && anrTraces < MAX_ANR_TRACES) {
                        try (InputStream raw = info.getTraceInputStream()) {
                            if (raw != null) {
                                List<String> trace = extractAnrTrace(raw);
                                if (!trace.isEmpty()) {
                                    anrTraces++;
                                    for (String line : trace) {
                                        out.append("  ").append(line).append('\n');
                                    }
                                }
                            }
                        } catch (Exception e) {
                            android.util.Log.w(TAG, "report: ANR trace read failed", e);
                        }
                    }
                }
            }
            out.append(EXITS_END).append('\n');
        }
    }

    /** Readable name for an `ApplicationExitInfo.REASON_*` code. */
    static String formatReason(int reason) {
        switch (reason) {
            case 0: return "UNKNOWN";
            case 1: return "EXIT_SELF";
            case 2: return "SIGNALED";
            case 3: return "LOW_MEMORY";
            case 4: return "CRASH";
            case 5: return "CRASH_NATIVE";
            case 6: return "ANR";
            case 7: return "INITIALIZATION_FAILURE";
            case 8: return "PERMISSION_CHANGE";
            case 9: return "EXCESSIVE_RESOURCE_USAGE";
            case 10: return "USER_REQUESTED";
            case 11: return "USER_STOPPED";
            case 12: return "DEPENDENCY_DIED";
            case 13: return "OTHER";
            case 14: return "FREEZER";
            case 15: return "PACKAGE_STATE_CHANGE";
            case 16: return "PACKAGE_UPDATED";
            default: return "REASON_" + reason;
        }
    }

    /** Shortens the app's process name to `main`, `:handheld`, `:player`, etc. */
    static String shortProcessName(String processName, String packageName) {
        if (processName == null || processName.trim().isEmpty()) return "unknown";
        String proc = processName.trim();
        if (packageName != null && !packageName.isEmpty()) {
            if (proc.equals(packageName)) return "main";
            if (proc.startsWith(packageName + ":")) return proc.substring(packageName.length());
        }
        int colon = proc.indexOf(':');
        return colon >= 0 ? proc.substring(colon) : proc;
    }

    /** Compact single-line summary of one `ApplicationExitInfo` entry. */
    static String formatExitLine(long timestampMs, String processName, String packageName, int pid, int reason, int status, String description) {
        String time;
        if (timestampMs > 0L) {
            SimpleDateFormat utc = new SimpleDateFormat("yyyy-MM-dd HH:mm:ss 'UTC'", Locale.US);
            utc.setTimeZone(TimeZone.getTimeZone("UTC"));
            time = utc.format(new Date(timestampMs));
        } else {
            time = "unknown-time";
        }
        StringBuilder b = new StringBuilder();
        b.append(time)
         .append("  ").append(shortProcessName(processName, packageName))
         .append(" (pid ").append(pid).append(")  ")
         .append(formatReason(reason))
         .append(" (status ").append(status).append(')');
        if (description != null) {
            String clean = description.replace('\r', ' ').replace('\n', ' ').trim().replaceAll("\\s+", " ");
            if (!clean.isEmpty()) {
                b.append(": ").append(clipLine(clean, DESC_MAX_CHARS));
            }
        }
        return b.toString();
    }

    /**
     * Reads at most {@link #TRACE_MAX_BYTES} from an ART ANR trace stream and extracts the `"main"` thread stack
     * (plus any lock-holder or PocketHandheld/PocketMvp/RenderThread/GLThread frames) within {@link #TRACE_MAX_LINES}.
     */
    static List<String> extractAnrTrace(InputStream raw) {
        List<String> out = new ArrayList<>();
        if (raw == null) return out;
        List<String> mainLines = new ArrayList<>();
        List<String> extraLines = new ArrayList<>();
        List<String> fallbackLines = new ArrayList<>();
        boolean mainTruncated = false;
        boolean seenPid = false;
        int section = 0; // 0 = none, 1 = main, 2 = extra
        int extraForThread = 0;
        boolean extraThreadTruncated = false;
        String lockHolderTid = null;
        try (BufferedReader reader = new BufferedReader(
                new InputStreamReader(new LimitedInputStream(raw, TRACE_MAX_BYTES), StandardCharsets.UTF_8))) {
            String line;
            while ((line = reader.readLine()) != null) {
                String trimmed = line.trim();
                if (trimmed.startsWith("----- pid ")) {
                    if (seenPid) break;
                    seenPid = true;
                    section = 0;
                    continue;
                }
                if (trimmed.startsWith("----- end ")) {
                    if (!mainLines.isEmpty()) break;
                    section = 0;
                    continue;
                }
                if (trimmed.isEmpty()) {
                    if (section == 2 && extraThreadTruncated && extraLines.size() < TRACE_MAX_LINES) {
                        extraLines.add("  ... (truncated)");
                    }
                    section = 0;
                    extraThreadTruncated = false;
                    continue;
                }
                if (trimmed.startsWith("\"")) {
                    if (section == 2 && extraThreadTruncated && extraLines.size() < TRACE_MAX_LINES) {
                        extraLines.add("  ... (truncated)");
                    }
                    extraThreadTruncated = false;
                    if (trimmed.startsWith("\"main\"") && mainLines.isEmpty()) {
                        section = 1;
                        mainLines.add(clipLine(trimmed, TRACE_LINE_MAX_CHARS));
                    } else if (isInterestingThread(trimmed, lockHolderTid) && extraLines.size() < TRACE_MAX_LINES) {
                        section = 2;
                        extraForThread = 1;
                        extraLines.add(clipLine(trimmed, TRACE_LINE_MAX_CHARS));
                    } else {
                        section = 0;
                    }
                    continue;
                }
                if (trimmed.startsWith("|")) {
                    continue;
                }
                if (section == 1) {
                    if (lockHolderTid == null) {
                        lockHolderTid = parseHeldByTid(trimmed);
                    }
                    if (mainLines.size() < TRACE_MAIN_MAX_LINES) {
                        mainLines.add("  " + clipLine(trimmed, TRACE_LINE_MAX_CHARS));
                    } else {
                        mainTruncated = true;
                    }
                } else if (section == 2) {
                    if (extraForThread < TRACE_EXTRA_MAX_LINES && extraLines.size() < TRACE_MAX_LINES) {
                        extraLines.add("  " + clipLine(trimmed, TRACE_LINE_MAX_CHARS));
                        extraForThread++;
                    } else {
                        extraThreadTruncated = true;
                    }
                } else if (mainLines.isEmpty() && extraLines.isEmpty() && fallbackLines.size() < TRACE_FALLBACK_MAX_LINES) {
                    fallbackLines.add(clipLine(trimmed, TRACE_LINE_MAX_CHARS));
                }
            }
            if (section == 2 && extraThreadTruncated && extraLines.size() < TRACE_MAX_LINES) {
                extraLines.add("  ... (truncated)");
            }
        } catch (IOException ignored) {
            // Return whatever bounded prefix was already decoded before the stream failed.
        }
        if (!mainLines.isEmpty()) {
            out.addAll(mainLines);
            if (mainTruncated && out.size() < TRACE_MAX_LINES) {
                out.add("  ... (truncated)");
            }
            for (String l : extraLines) {
                if (out.size() >= TRACE_MAX_LINES) break;
                out.add(l);
            }
        } else if (!extraLines.isEmpty()) {
            for (String l : extraLines) {
                if (out.size() >= TRACE_MAX_LINES) break;
                out.add(l);
            }
        } else {
            out.addAll(fallbackLines);
        }
        return out;
    }

    private static boolean isInterestingThread(String header, String lockHolderTid) {
        if (lockHolderTid != null && hasToken(header, lockHolderTid)) return true;
        int endQuote = header.indexOf('"', 1);
        if (endQuote <= 1) return false;
        String name = header.substring(1, endQuote).toLowerCase(Locale.US);
        return name.startsWith("pockethandheld")
                || name.startsWith("pocketmvp")
                || name.startsWith("renderthread")
                || name.startsWith("glthread");
    }

    private static boolean hasToken(String text, String token) {
        int at = text.indexOf(token);
        while (at >= 0) {
            boolean leftOk = at == 0 || Character.isWhitespace(text.charAt(at - 1));
            int end = at + token.length();
            boolean rightOk = end == text.length() || Character.isWhitespace(text.charAt(end));
            if (leftOk && rightOk) return true;
            at = text.indexOf(token, at + 1);
        }
        return false;
    }

    private static String parseHeldByTid(String line) {
        String needle = "held by thread ";
        int at = line.indexOf(needle);
        if (at < 0) return null;
        int start = at + needle.length();
        int end = start;
        while (end < line.length() && Character.isDigit(line.charAt(end))) end++;
        return end > start ? "tid=" + line.substring(start, end) : null;
    }

    private static String clipLine(String s, int maxChars) {
        if (s.length() <= maxChars) return s;
        return s.substring(0, maxChars) + "...";
    }

    /** InputStream capped at a fixed byte count so large ANR traces are never buffered whole. */
    private static final class LimitedInputStream extends InputStream {
        private final InputStream in;
        private int remaining;

        LimitedInputStream(InputStream in, int maxBytes) {
            this.in = in;
            this.remaining = Math.max(0, maxBytes);
        }

        @Override
        public int read() throws IOException {
            if (remaining <= 0) return -1;
            int b = in.read();
            if (b >= 0) remaining--;
            return b;
        }

        @Override
        public int read(byte[] b, int off, int len) throws IOException {
            if (len <= 0) return 0;
            if (remaining <= 0) return -1;
            int n = in.read(b, off, Math.min(len, remaining));
            if (n > 0) remaining -= n;
            return n;
        }

        @Override
        public void close() throws IOException {
            in.close();
        }
    }

    /** `threadtime`: `MM-DD HH:MM:SS.mmm  PID  TID L TAG: message` as {pid, tid, level, tag}; null for any other line. */
    private static String[] fields(String line) {
        String[] p = line.trim().split("\\s+", 7);
        if (p.length < 6 || p[4].length() != 1) return null;
        String tag = p[5].endsWith(":") ? p[5].substring(0, p[5].length() - 1) : p[5];
        return new String[]{p[2], p[3], p[4], tag};
    }

    /** The share sheet with the text; "ok" once it is on screen, "failed" when Android has nothing to share with. */
    static String share(Activity a, String text, String title) {
        return onUi(a, () -> {
            Intent send = new Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_SUBJECT, "pocket-ui problem report").putExtra(Intent.EXTRA_TEXT, text);
            a.startActivity(Intent.createChooser(send, title));
        });
    }

    /** The clipboard with the text; Android 13 shows its own "copied" note, older ones a toast. */
    static String copy(Activity a, String text) {
        return onUi(a, () -> {
            ClipboardManager cm = (ClipboardManager) a.getSystemService(Context.CLIPBOARD_SERVICE);
            if (cm == null) throw new IllegalStateException("no clipboard");
            cm.setPrimaryClip(ClipData.newPlainText("pocket-ui problem report", text));
        });
    }

    private static String onUi(Activity a, Runnable work) {
        final CountDownLatch done = new CountDownLatch(1);
        final boolean[] ok = {false};
        a.runOnUiThread(() -> {
            try {
                work.run();
                ok[0] = true;
            } catch (RuntimeException e) {
                android.util.Log.w(TAG, "report: hand-over failed", e);
            } finally {
                done.countDown();
            }
        });
        try {
            return done.await(5, TimeUnit.SECONDS) && ok[0] ? "ok" : "failed";
        } catch (InterruptedException e) {
            return "failed";
        }
    }
}
