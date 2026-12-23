package xyz.pocketui.app;

import android.view.InputDevice;

/**
 * Verifies {@link InputRoster#line} guards {@link InputDevice#isExternal()} behind API 29 so
 * Android 8 and 9 (API 26-28) never crash with {@link NoSuchMethodError}.
 */
public final class InputRosterTest {
    private static final class StubDevice extends InputDevice {
        private final int id;
        private final String descriptor;
        private final String name;
        private final int vendor;
        private final int product;
        private final Boolean external; // null => simulates pre-API-29 missing method
        private int isExternalCalls;

        StubDevice(int id, String descriptor, String name, int vendor, int product, Boolean external) {
            this.id = id;
            this.descriptor = descriptor;
            this.name = name;
            this.vendor = vendor;
            this.product = product;
            this.external = external;
        }

        @Override public int getId() { return id; }
        @Override public String getDescriptor() { return descriptor; }
        @Override public String getName() { return name; }
        @Override public int getVendorId() { return vendor; }
        @Override public int getProductId() { return product; }

        @Override
        public boolean isExternal() {
            isExternalCalls++;
            if (external == null) {
                throw new NoSuchMethodError("android.view.InputDevice.isExternal()Z");
            }
            return external;
        }
    }

    private static void require(boolean cond, String msg) {
        if (!cond) throw new AssertionError(msg);
    }

    private static void requireEq(String actual, String expected, String msg) {
        if (!expected.equals(actual)) {
            throw new AssertionError(msg + ": expected=[" + expected + "] actual=[" + actual + "]");
        }
    }

    public static void main(String[] args) {
        // API 26 and 28: isExternal() does not exist on Android 8/9 and must not be called.
        StubDevice api26 = new StubDevice(7, "usb\t1", "8BitDo\nSN30", 0x2dc8, 0x6001, null);
        String line26 = InputRoster.line(api26, "1", 26);
        requireEq(line26, "7\tusb 1\t8BitDo SN30\t11720\t24577\t1", "API 26 omits external column");
        require(api26.isExternalCalls == 0, "API 26 must not invoke InputDevice.isExternal()");

        StubDevice api28 = new StubDevice(8, "bt-pad", "DualShock 4", 0x054c, 0x09cc, null);
        String line28 = InputRoster.line(api28, "0", 28);
        requireEq(line28, "8\tbt-pad\tDualShock 4\t1356\t2508\t0", "API 28 omits external column");
        require(api28.isExternalCalls == 0, "API 28 must not invoke InputDevice.isExternal()");

        // API 29+: isExternal() is called and appended as column 7 ("1" or "0").
        StubDevice ext29 = new StubDevice(9, "bt-ds5", "DualSense", 0x054c, 0x0ce6, Boolean.TRUE);
        String line29Ext = InputRoster.line(ext29, "1", 29);
        requireEq(line29Ext, "9\tbt-ds5\tDualSense\t1356\t3302\t1\t1", "API 29 external pad includes 1");
        require(ext29.isExternalCalls == 1, "API 29 invokes isExternal() once");

        StubDevice int34 = new StubDevice(2, "builtin", "retrogame_joypad", 0x0001, 0x0002, Boolean.FALSE);
        String line34Int = InputRoster.line(int34, "0", 34);
        requireEq(line34Int, "2\tbuiltin\tretrogame_joypad\t1\t2\t0\t0", "API 34 internal pad includes 0");
        require(int34.isExternalCalls == 1, "API 34 invokes isExternal() once");

        System.out.println("InputRosterTest ok");
    }
}
