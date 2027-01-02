package xyz.pocketui.app;

import android.app.ApplicationExitInfo;

import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.List;

/**
 * Android 11+ exit summaries and bounded ANR trace extraction (ReportSupport).
 * Runs on the JVM:
 *   javac --release 8 -cp android.jar -d out android/java/xyz/pocketui/app/ReportSupport.java \
 *     android/java/xyz/pocketui/app/UpdateInstaller.java android/java/xyz/pocketui/app/Extras.java \
 *     android/java/xyz/pocketui/app/EmulatorKeys.java ... scripts/android/test/ReportSupportTest.java
 *   java -cp out:android.jar xyz.pocketui.app.ReportSupportTest
 */
public final class ReportSupportTest {
    private static void require(boolean value, String message) {
        if (!value) throw new AssertionError(message);
    }

    private static final class CountingInputStream extends InputStream {
        private final byte[] chunk;
        private final long totalBytes;
        long bytesRead;
        boolean closed;

        CountingInputStream(byte[] chunk, long totalBytes) {
            this.chunk = chunk;
            this.totalBytes = totalBytes;
        }

        @Override
        public int read() {
            if (bytesRead >= totalBytes) return -1;
            int b = chunk[(int) (bytesRead % chunk.length)] & 0xff;
            bytesRead++;
            return b;
        }

        @Override
        public int read(byte[] b, int off, int len) {
            if (bytesRead >= totalBytes) return -1;
            int n = (int) Math.min(len, totalBytes - bytesRead);
            for (int i = 0; i < n; i++) {
                b[off + i] = chunk[(int) ((bytesRead + i) % chunk.length)];
            }
            bytesRead += n;
            return n;
        }

        @Override
        public void close() {
            closed = true;
        }
    }

    public static void main(String[] args) {
        // Every ApplicationExitInfo.REASON_* constant maps to its readable name.
        require("UNKNOWN".equals(ReportSupport.formatReason(ApplicationExitInfo.REASON_UNKNOWN)), "UNKNOWN");
        require("EXIT_SELF".equals(ReportSupport.formatReason(ApplicationExitInfo.REASON_EXIT_SELF)), "EXIT_SELF");
        require("SIGNALED".equals(ReportSupport.formatReason(ApplicationExitInfo.REASON_SIGNALED)), "SIGNALED");
        require("LOW_MEMORY".equals(ReportSupport.formatReason(ApplicationExitInfo.REASON_LOW_MEMORY)), "LOW_MEMORY");
        require("CRASH".equals(ReportSupport.formatReason(ApplicationExitInfo.REASON_CRASH)), "CRASH");
        require("CRASH_NATIVE".equals(ReportSupport.formatReason(ApplicationExitInfo.REASON_CRASH_NATIVE)), "CRASH_NATIVE");
        require("ANR".equals(ReportSupport.formatReason(ApplicationExitInfo.REASON_ANR)), "ANR");
        require("INITIALIZATION_FAILURE".equals(ReportSupport.formatReason(ApplicationExitInfo.REASON_INITIALIZATION_FAILURE)), "INIT");
        require("PERMISSION_CHANGE".equals(ReportSupport.formatReason(ApplicationExitInfo.REASON_PERMISSION_CHANGE)), "PERM");
        require("EXCESSIVE_RESOURCE_USAGE".equals(ReportSupport.formatReason(ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE)), "EXCESSIVE");
        require("USER_REQUESTED".equals(ReportSupport.formatReason(ApplicationExitInfo.REASON_USER_REQUESTED)), "USER_REQUESTED");
        require("USER_STOPPED".equals(ReportSupport.formatReason(ApplicationExitInfo.REASON_USER_STOPPED)), "USER_STOPPED");
        require("DEPENDENCY_DIED".equals(ReportSupport.formatReason(ApplicationExitInfo.REASON_DEPENDENCY_DIED)), "DEP");
        require("OTHER".equals(ReportSupport.formatReason(ApplicationExitInfo.REASON_OTHER)), "OTHER");
        require("FREEZER".equals(ReportSupport.formatReason(ApplicationExitInfo.REASON_FREEZER)), "FREEZER");
        require("PACKAGE_STATE_CHANGE".equals(ReportSupport.formatReason(ApplicationExitInfo.REASON_PACKAGE_STATE_CHANGE)), "PKG_STATE");
        require("PACKAGE_UPDATED".equals(ReportSupport.formatReason(ApplicationExitInfo.REASON_PACKAGE_UPDATED)), "PKG_UPDATED");
        require("REASON_99".equals(ReportSupport.formatReason(99)), "unknown numeric reason");

        // Process names shorten to main / :handheld / :player.
        require("main".equals(ReportSupport.shortProcessName("xyz.pocketui.app", "xyz.pocketui.app")), "main proc");
        require(":handheld".equals(ReportSupport.shortProcessName("xyz.pocketui.app:handheld", "xyz.pocketui.app")), ":handheld");
        require(":player".equals(ReportSupport.shortProcessName("xyz.pocketui.app:player", "xyz.pocketui.app")), ":player");
        require("unknown".equals(ReportSupport.shortProcessName(null, "xyz.pocketui.app")), "null proc");

        // Exit summary formatting: UTC timestamp, single-line description, null description omitted.
        long ts = 1798486931000L; // 2026-12-28 19:42:11 UTC
        String line = ReportSupport.formatExitLine(ts, "xyz.pocketui.app:handheld", "xyz.pocketui.app", 28419,
                ApplicationExitInfo.REASON_ANR, 0, "Input dispatching timed out\nwaiting for window");
        require("2026-12-28 19:42:11 UTC  :handheld (pid 28419)  ANR (status 0): Input dispatching timed out waiting for window".equals(line),
                "unexpected exit line: " + line);
        String noDesc = ReportSupport.formatExitLine(0L, "xyz.pocketui.app:player", "xyz.pocketui.app", 28300,
                ApplicationExitInfo.REASON_USER_REQUESTED, 0, null);
        require("unknown-time  :player (pid 28300)  USER_REQUESTED (status 0)".equals(noDesc), "unexpected no-desc line: " + noDesc);

        // Realistic ART ANR trace: extracts "main", lock-holder thread, and RenderThread; ignores other processes and metadata.
        String sampleTrace = ""
                + "----- pid 28419 at 2026-12-28 19:42:11.000000000+0000 -----\n"
                + "Cmd line: xyz.pocketui.app:handheld\n"
                + "DALVIK THREADS (42):\n"
                + "\"Signal Catcher\" daemon prio=10 tid=6 Runnable\n"
                + "  | group=\"system\" sCount=0\n"
                + "  native: #00 pc 0000000000012345  /system/lib64/libart.so\n"
                + "\n"
                + "\"main\" prio=5 tid=1 Blocked\n"
                + "  | group=\"main\" sCount=1 ucsCount=0 flags=1\n"
                + "  | sysTid=28419 nice=0 cgrp=default\n"
                + "  at xyz.pocketui.app.HandheldActivity.onResume(HandheldActivity.java:88)\n"
                + "  - waiting to lock <0x0a1b2c3d> (a java.lang.Object) held by thread 17\n"
                + "  at android.app.Activity.performResume(Activity.java:8100)\n"
                + "\n"
                + "\"Binder:28419_1\" prio=5 tid=8 Native\n"
                + "  native: #00 pc 0000000000089abc  /apex/com.android.runtime/lib64/bionic/libc.so\n"
                + "\n"
                + "\"LibraryScan\" prio=5 tid=17 Runnable\n"
                + "  | group=\"main\" sCount=0\n"
                + "  at xyz.pocketui.app.DocumentTree.scan(DocumentTree.java:210)\n"
                + "  - locked <0x0a1b2c3d> (a java.lang.Object)\n"
                + "\n"
                + "\"PocketHandheld\" prio=5 tid=19 Native\n"
                + "  native: #00 pc 0000000000234def  /data/app/xyz.pocketui.app/lib/arm64/libpocket_handheld.so\n"
                + "\n"
                + "----- end 28419 -----\n"
                + "----- pid 999 at 2026-12-28 19:42:12.000000000+0000 -----\n"
                + "\"main\" prio=5 tid=1 Native\n"
                + "  at com.android.server.SystemServer.run(SystemServer.java:500)\n";

        List<String> extracted = ReportSupport.extractAnrTrace(new ByteArrayInputStream(sampleTrace.getBytes(StandardCharsets.UTF_8)));
        String joined = String.join("\n", extracted);
        require(extracted.size() <= ReportSupport.TRACE_MAX_LINES, "within line cap: " + extracted.size());
        require(joined.contains("\"main\" prio=5 tid=1 Blocked"), "has main header: " + joined);
        require(joined.contains("HandheldActivity.onResume"), "has main frame: " + joined);
        require(joined.contains("\"LibraryScan\" prio=5 tid=17 Runnable"), "has lock-holder thread: " + joined);
        require(joined.contains("DocumentTree.scan"), "has lock-holder frame: " + joined);
        require(joined.contains("\"PocketHandheld\" prio=5 tid=19 Native"), "has PocketHandheld thread: " + joined);
        require(!joined.contains("Signal Catcher"), "skips Signal Catcher: " + joined);
        require(!joined.contains("Binder:28419_1"), "skips unrelated Binder thread: " + joined);
        require(!joined.contains("SystemServer.run"), "stops before second pid: " + joined);
        require(!joined.contains("| group="), "strips ART metadata lines: " + joined);

        // Multi-MB stream is strictly capped at TRACE_MAX_BYTES and closed cleanly.
        byte[] hugeFrame = "  at xyz.pocketui.app.Huge.frame(Huge.java:1)\n".getBytes(StandardCharsets.UTF_8);
        String header = "\"main\" prio=5 tid=1 Runnable\n";
        byte[] prefix = header.getBytes(StandardCharsets.UTF_8);
        CountingInputStream huge = new CountingInputStream(hugeFrame, 10L * 1024 * 1024);
        InputStream combined = new InputStream() {
            int pos = 0;
            @Override public int read() throws IOException {
                return pos < prefix.length ? (prefix[pos++] & 0xff) : huge.read();
            }
            @Override public int read(byte[] b, int off, int len) throws IOException {
                if (pos < prefix.length) {
                    int n = Math.min(len, prefix.length - pos);
                    System.arraycopy(prefix, pos, b, off, n);
                    pos += n;
                    return n;
                }
                return huge.read(b, off, len);
            }
            @Override public void close() { huge.close(); }
        };
        List<String> bounded = ReportSupport.extractAnrTrace(combined);
        require(huge.closed, "stream must be closed");
        require(huge.bytesRead <= ReportSupport.TRACE_MAX_BYTES, "read exceeded 64 KiB cap: " + huge.bytesRead);
        require(bounded.size() <= ReportSupport.TRACE_MAX_LINES, "bounded lines: " + bounded.size());
        require(String.join("\n", bounded).contains("(truncated)"), "marks truncated main stack");

        // Failing and null streams never throw.
        require(ReportSupport.extractAnrTrace(null).isEmpty(), "null stream returns empty");
        InputStream broken = new InputStream() {
            @Override public int read() throws IOException { throw new IOException("simulated failure"); }
        };
        require(ReportSupport.extractAnrTrace(broken).isEmpty(), "broken stream returns empty");

        System.out.println("ReportSupportTest ok");
    }
}
