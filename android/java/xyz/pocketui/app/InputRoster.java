package xyz.pocketui.app;

import android.os.Build;
import android.view.InputDevice;

/** Formats gamepad roster lines sent from {@link PlayerActivity} to Rust ({@code android_pads}). */
final class InputRoster {
    private InputRoster() {}

    /**
     * One tab-separated gamepad line: {@code id, descriptor, name, vendor, product, vibrator[, external]}.
     * {@link InputDevice#isExternal()} was added in API 29; on API 26-28 the optional seventh column is
     * omitted so older Android versions never throw {@link NoSuchMethodError}.
     */
    static String line(InputDevice device, String vibrator) {
        return line(device, vibrator, Build.VERSION.SDK_INT);
    }

    static String line(InputDevice device, String vibrator, int sdkInt) {
        String descriptor = sanitize(device.getDescriptor());
        String name = sanitize(device.getName());
        String base = device.getId()
                + "\t" + descriptor
                + "\t" + name
                + "\t" + device.getVendorId()
                + "\t" + device.getProductId()
                + "\t" + vibrator;
        if (sdkInt >= 29) {
            return base + "\t" + (device.isExternal() ? "1" : "0");
        }
        return base;
    }

    private static String sanitize(String value) {
        return value == null ? "" : value.replace('\t', ' ').replace('\n', ' ');
    }
}
