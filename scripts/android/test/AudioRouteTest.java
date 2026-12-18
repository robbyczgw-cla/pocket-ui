package xyz.pocketui.app;

import android.media.AudioDeviceInfo;

public final class AudioRouteTest {
    private static void check(boolean cond, String msg) {
        if (!cond) throw new AssertionError(msg);
    }

    public static void main(String[] args) {
        // Every wired, USB dongle/headset, Bluetooth A2DP, BLE headset and hearing aid counts as headphones.
        int[] headphones = {
            AudioDeviceInfo.TYPE_WIRED_HEADPHONES,
            AudioDeviceInfo.TYPE_WIRED_HEADSET,
            AudioDeviceInfo.TYPE_USB_HEADSET,
            AudioDeviceInfo.TYPE_USB_DEVICE,
            AudioDeviceInfo.TYPE_BLUETOOTH_A2DP,
            AudioDeviceInfo.TYPE_HEARING_AID,
            AudioDeviceInfo.TYPE_BLE_HEADSET,
        };
        for (int type : headphones) {
            check(AudioRoute.isHeadphoneType(type), "expected headphone type: " + type);
        }

        // Built-in speakers and external TV/HDMI outputs never trigger headphone disconnect auto-pause.
        int[] nonHeadphones = {
            AudioDeviceInfo.TYPE_BUILTIN_SPEAKER,
            AudioDeviceInfo.TYPE_BUILTIN_EARPIECE,
            AudioDeviceInfo.TYPE_HDMI,
            AudioDeviceInfo.TYPE_HDMI_ARC,
            AudioDeviceInfo.TYPE_HDMI_EARC,
            AudioDeviceInfo.TYPE_UNKNOWN,
        };
        for (int type : nonHeadphones) {
            check(!AudioRoute.isHeadphoneType(type), "unexpected headphone type: " + type);
        }

        // Becoming noisy always auto-pauses; device removal only triggers when no headphones remain attached.
        check(AudioRoute.shouldAutoPause(true, false, false), "ACTION_AUDIO_BECOMING_NOISY must auto-pause");
        check(AudioRoute.shouldAutoPause(true, false, true), "ACTION_AUDIO_BECOMING_NOISY pauses even before device list settles");
        check(AudioRoute.shouldAutoPause(false, true, false), "removing the last headphone output must auto-pause");
        check(!AudioRoute.shouldAutoPause(false, true, true), "switching from one headphone output to another must not pause");
        check(!AudioRoute.shouldAutoPause(false, false, false), "non-headphone removal must not pause");
        check(!AudioRoute.shouldAutoPause(false, false, true), "non-headphone removal with headphones still attached must not pause");

        System.out.println("PASS: AudioRoute classifies wired/USB/Bluetooth headphones and triggers disconnect auto-pause cleanly");
    }
}
