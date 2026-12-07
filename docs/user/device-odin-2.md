# AYN Odin 2 family

The **AYN Odin 2**, **Odin 2 Mini** and **Odin 2 Portal** can run pocket-ui OS from an SD card or pocket-ui for Android
as an app.

- **Edition:** SD card image (one per model), or the [Android app](device-android.md)
- **Status:** Experimental (the Odin 2 Mini card has been tested on real hardware)
- **Get it:** [Install page: AYN Odin 2](https://pocketui.xyz/install.html#odin), with setup notes next to each download

## Good to know

- **Boot helper (one-time setup):** If your handheld already boots ROCKNIX from SD, skip this step. Otherwise, install
  ROCKNIX's boot helper (ROCKNIX ABL) once from the `rocknix_abl` folder of the ROCKNIX SM8550 20261001 image. It
  replaces the bootloader (`abl_a` and `abl_b`), so run `backup_abl.sh` first and copy the backup to your computer.
- **Buttons:** The Odin 2 Mini and Portal start with the Xbox menu layout (A on the bottom), while the Odin 2 starts
  with Nintendo (A on the right). You can change this at any time ([Button layout](controls.md#button-layout)). In the
  Android app, menus follow the Odin's Controller style setting ([Android](android-mvp.md)).
- **Screen:** 1920×1080.
- **Sleep:** Stock ROCKNIX does not support deep sleep on these chips. Pressing Power or leaving the handheld idle turns
  off the screen and pauses your game. Use Settings → System → Sleep & power → **Switch off after** to save and shut
  down automatically after a longer idle period on battery.
- **Fan:** ROCKNIX controls the fan directly, so pocket-ui's fan settings do not apply.
- **What it plays:** Everything from NES through PS2, GameCube, Wii and 3DS, plus selected PS3, Wii U and PS Vita games.

## Known limits

- Newer ROCKNIX images from 20261101 onward include OpenABL instead of the older boot helper, which has not yet been
  tested with this card.
- Touch input, stick LEDs, rumble, standby drain, 120 Hz pacing and Zink still need reports from real hardware
  ([Experimental SM8550 handhelds](other-handhelds.md#experimental-sm8550-handhelds)).

## More

[Image or app?](https://pocketui.xyz/install.html#card-or-app) · [Report a problem](troubleshooting.md#report-a-problem) ·
testers welcome in #testers on [Discord](https://discord.gg/sDqUV4M49g)
