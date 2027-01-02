package xyz.pocketui.app;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.media.AudioAttributes;
import android.media.AudioDeviceCallback;
import android.media.AudioDeviceInfo;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.os.Handler;

/** Android's word on who may be heard, and on where it is heard: the sound's focus, headphones that go, the screen that goes dark. */
final class MediaFocus implements MediaCore.Focus {
    private final Context app;
    private final AudioManager audio;
    private final Handler control;
    private MediaCore core;
    private AudioFocusRequest now;

    MediaFocus(Context app, Handler control) {
        this.app = app;
        this.control = control;
        audio = (AudioManager) app.getSystemService(Context.AUDIO_SERVICE);
    }

    @Override public int ask() {
        drop();
        // What an earlier request still hears of is not said of this one.
        final AudioFocusRequest[] mine = new AudioFocusRequest[1];
        mine[0] = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
            .setAudioAttributes(new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_MOVIE).build())
            .setAcceptsDelayedFocusGain(true)
            .setOnAudioFocusChangeListener(change -> { if (now == mine[0]) changed(change); }, control)
            .build();
        now = mine[0];
        int got = audio.requestAudioFocus(now);
        if (got == AudioManager.AUDIOFOCUS_REQUEST_GRANTED) return HELD;
        if (got == AudioManager.AUDIOFOCUS_REQUEST_DELAYED) return LATER;
        now = null;
        return NO;
    }
    @Override public void drop() {
        if (now != null) audio.abandonAudioFocusRequest(now);
        now = null;
    }
    private void changed(int change) {
        switch (change) {
            case AudioManager.AUDIOFOCUS_GAIN: core.focusBack(); break;
            case AudioManager.AUDIOFOCUS_LOSS: core.focusGone(); break;
            case AudioManager.AUDIOFOCUS_LOSS_TRANSIENT: core.focusAway(); break;
            case AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK: core.focusDuck(); break;
            default:
        }
    }

    private final BroadcastReceiver heard = new BroadcastReceiver() { @Override public void onReceive(Context context, Intent intent) {
        if (Intent.ACTION_SCREEN_OFF.equals(intent.getAction())) core.screenOff(); else core.stop(MediaCore.PAUSE);
    } };
    private final AudioDeviceCallback devices = new AudioDeviceCallback() { @Override public void onAudioDevicesRemoved(AudioDeviceInfo[] gone) {
        for (AudioDeviceInfo device : gone) if (device.isSink() && worn(device.getType())) { core.stop(MediaCore.PAUSE); return; }
    } };

    /** Headphones, also wireless ones: without them the speaker would go on for everyone. */
    static boolean worn(int type) {
        switch (type) {
            case AudioDeviceInfo.TYPE_WIRED_HEADSET: case AudioDeviceInfo.TYPE_WIRED_HEADPHONES: case AudioDeviceInfo.TYPE_BLUETOOTH_A2DP:
            case AudioDeviceInfo.TYPE_USB_DEVICE: case AudioDeviceInfo.TYPE_USB_HEADSET: case AudioDeviceInfo.TYPE_HEARING_AID:
            case 26: case 27: // TYPE_BLE_HEADSET, TYPE_BLE_SPEAKER (Android 12 and 13)
                return true;
            default: return false;
        }
    }

    String outputs() {
        java.util.List<String> all = new java.util.ArrayList<>();
        for (AudioDeviceInfo device : audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS)) all.add(device.getType() + " " + device.getProductName());
        java.util.Collections.sort(all);
        return all.toString();
    }

    void watch(MediaCore core) {
        this.core = core;
        IntentFilter filter = new IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY);
        filter.addAction(Intent.ACTION_SCREEN_OFF);
        // Only the system sends these two.
        if (android.os.Build.VERSION.SDK_INT >= 33) app.registerReceiver(heard, filter, null, control, Context.RECEIVER_NOT_EXPORTED);
        else app.registerReceiver(heard, filter, null, control);
        audio.registerAudioDeviceCallback(devices, control);
    }
    void rest() {
        drop();
        app.unregisterReceiver(heard);
        audio.unregisterAudioDeviceCallback(devices);
    }
}
