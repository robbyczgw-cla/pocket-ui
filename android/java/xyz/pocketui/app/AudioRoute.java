package xyz.pocketui.app;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.media.AudioDeviceCallback;
import android.media.AudioDeviceInfo;
import android.media.AudioManager;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;

/** Identify the stream's actual output and watch for headphone or Bluetooth audio disconnects. */
final class AudioRoute {
    // Numeric constants kept in sync with Android SDK so Java 8 / minSdk 26 checks stay clean.
    private static final int TYPE_HEARING_AID_COMPAT = 23;
    private static final int TYPE_BLE_HEADSET_COMPAT = 26;

    static String localOutput(Context context, String streamDevice) {
        final int id;
        try { id = Integer.parseInt(streamDevice); } catch (NumberFormatException invalid) { return "false"; }
        AudioManager audio = (AudioManager)context.getSystemService(Context.AUDIO_SERVICE);
        for (AudioDeviceInfo device : audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS)) {
            if (device.getId() != id) continue;
            int type = device.getType();
            return Boolean.toString(type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER
                || type == AudioDeviceInfo.TYPE_WIRED_HEADSET || type == AudioDeviceInfo.TYPE_WIRED_HEADPHONES);
        }
        return "false";
    }

    /** True for wired 3.5 mm, USB headset/DAC, Bluetooth A2DP/BLE headphones, or hearing aids; false for speaker or HDMI. */
    static boolean isHeadphoneType(int type) {
        return type == AudioDeviceInfo.TYPE_WIRED_HEADPHONES
            || type == AudioDeviceInfo.TYPE_WIRED_HEADSET
            || type == AudioDeviceInfo.TYPE_USB_HEADSET
            || type == AudioDeviceInfo.TYPE_USB_DEVICE
            || type == AudioDeviceInfo.TYPE_BLUETOOTH_A2DP
            || type == TYPE_HEARING_AID_COMPAT
            || type == TYPE_BLE_HEADSET_COMPAT;
    }

    /** True if any private headphone or Bluetooth audio output is currently attached. */
    static boolean hasHeadphones(Context context) {
        AudioManager audio = (AudioManager)context.getSystemService(Context.AUDIO_SERVICE);
        if (audio == null) return false;
        for (AudioDeviceInfo device : audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS)) {
            if (isHeadphoneType(device.getType())) return true;
        }
        return false;
    }

    /** Pure disconnect decision: trigger on ACTION_AUDIO_BECOMING_NOISY or when the last headphone output leaves. */
    static boolean shouldAutoPause(boolean becomingNoisy, boolean removedHeadphone, boolean stillHasHeadphones) {
        return becomingNoisy || (removedHeadphone && !stillHasHeadphones);
    }

    /** Watches both ACTION_AUDIO_BECOMING_NOISY and AudioDeviceCallback removals while the player is active. */
    static final class DisconnectWatch {
        private BroadcastReceiver noisyReceiver;
        private AudioDeviceCallback deviceCallback;
        private AudioManager audioManager;

        static DisconnectWatch start(Context context, Runnable onDisconnect) {
            DisconnectWatch watch = new DisconnectWatch();
            watch.audioManager = (AudioManager)context.getSystemService(Context.AUDIO_SERVICE);
            watch.noisyReceiver = new BroadcastReceiver() {
                @Override public void onReceive(Context c, Intent intent) {
                    if (intent != null && AudioManager.ACTION_AUDIO_BECOMING_NOISY.equals(intent.getAction())) {
                        onDisconnect.run();
                    }
                }
            };
            IntentFilter filter = new IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY);
            try {
                if (Build.VERSION.SDK_INT >= 33) {
                    context.registerReceiver(watch.noisyReceiver, filter, Context.RECEIVER_NOT_EXPORTED);
                } else {
                    context.registerReceiver(watch.noisyReceiver, filter);
                }
            } catch (RuntimeException e) {
                watch.noisyReceiver = null;
            }
            if (watch.audioManager != null) {
                watch.deviceCallback = new AudioDeviceCallback() {
                    @Override public void onAudioDevicesRemoved(AudioDeviceInfo[] removedDevices) {
                        boolean removedHeadphone = false;
                        if (removedDevices != null) {
                            for (AudioDeviceInfo info : removedDevices) {
                                if (info != null && info.isSink() && isHeadphoneType(info.getType())) {
                                    removedHeadphone = true;
                                    break;
                                }
                            }
                        }
                        if (shouldAutoPause(false, removedHeadphone, hasHeadphones(context))) {
                            onDisconnect.run();
                        }
                    }
                };
                try {
                    watch.audioManager.registerAudioDeviceCallback(watch.deviceCallback, new Handler(Looper.getMainLooper()));
                } catch (RuntimeException e) {
                    watch.deviceCallback = null;
                }
            }
            return watch;
        }

        void stop(Context context) {
            if (noisyReceiver != null) {
                try { context.unregisterReceiver(noisyReceiver); } catch (RuntimeException ignored) { }
                noisyReceiver = null;
            }
            if (audioManager != null && deviceCallback != null) {
                try { audioManager.unregisterAudioDeviceCallback(deviceCallback); } catch (RuntimeException ignored) { }
                deviceCallback = null;
            }
            audioManager = null;
        }
    }
}
