# Retroid Pocket 5, Flip 2, 6, Nova and Classic

The easiest option on these Retroid handhelds is **pocket-ui for Android**: keep Android and install one app. The SD
card images are newer and still need testing on real hardware.

- **Edition:** [Android app](device-android.md) (recommended), or SD card image
- **Status:** Pocket 5, Flip 2 (standard and Visionox), Pocket 6, Nova and Classic cards are in Beta and have not yet
  been tested on real hardware
- **Get it:** [Pocket 5 and Flip 2](https://pocketui.xyz/install.html#rp5) ·
  [Pocket 6 and Nova](https://pocketui.xyz/install.html#rp6) ·
  [Pocket Classic](https://pocketui.xyz/install.html#rp-classic) · [Android app](https://pocketui.xyz/install.html#android)

## Pocket 5 and Flip 2

- Built on the same chip family as the Mini V2 (Snapdragon 865), so almost everything works the same way.
- **Check the boot menu first:** Hold Volume Down + Power. If you see **Loader**, boot the card from there and nothing
  gets flashed. If the menu only shows **Android** and **UEFI**, the card requires OpenABL once. OpenABL replaces the
  bootloader and can brick the handheld if something goes wrong, so read the risk and backup steps on the install page
  first.
- **Match the image to your screen:** 12 GB models with the Visionox screen need the dedicated Visionox beta image,
  while all other models use the standard image. Flashing the wrong one simply leaves the screen black.
- On these wider screens, the shelf is centered and Settings uses larger text. Closing the Flip 2's lid puts it to
  sleep.
- Details: [Other Retroid devices](other-handhelds.md#other-retroid-devices).

## Pocket 6 and Nova

- Powered by the Snapdragon 8 Gen 2 (SM8550). The Pocket 6 image comes in two versions: stick above the D-pad, or D-pad
  on top. The Pocket 6 runs at 1920×1080 and the Nova at 1280×960.
- **Try Retroid's UEFI first:** Hold Volume Down + Power, turn Secure Boot off, and choose UEFI. Nothing gets flashed.
  If it drops back to the boot menu, the card requires OpenABL once, with the same risk noted above.
- **Sleep:** Stock ROCKNIX does not support deep sleep on these chips. Pressing Power or leaving the handheld idle turns
  off the screen and pauses your game. Use Settings → System → Sleep & power → **Switch off after** to save and shut
  down automatically after a longer idle period on battery.
- **Fan:** ROCKNIX controls the fan directly, so pocket-ui's fan settings do not apply.
- **What it plays:** Everything from NES through PS2, GameCube, Wii and 3DS, plus selected PS3, Wii U and PS Vita games.
- Details: [Experimental SM8550 handhelds](other-handhelds.md#experimental-sm8550-handhelds).

## Retroid Pocket Classic

Features a 1240×1080 touchscreen with no analog sticks, and ROCKNIX controls the fan. The beta image boots the original
Retroid Pocket Classic, Classic Rev Q and Classic 6 Rev Q (it is not for the six-button Classic without Rev Q). It
requires ROCKNIX 20261101's OpenABL (v1.2) to be installed beforehand and never flashes a bootloader itself.
Details: [Retroid Pocket Classic beta](other-handhelds.md#retroid-pocket-classic-beta).

## Known limits

- These SD card images have not yet been confirmed to boot on real hardware. Let us know whether menu and game audio
  work on yours.
- On the Pocket 6 and Nova, touch input, stick LEDs, rumble, standby drain and 120 Hz pacing still need reports from
  real hardware.
- On the Classic, sleep, audio, touch input and controls still need live testing.

## More

[Image or app?](https://pocketui.xyz/install.html#card-or-app) · [Report a problem](troubleshooting.md#report-a-problem) ·
testers welcome in #testers on [Discord](https://discord.gg/sDqUV4M49g)
