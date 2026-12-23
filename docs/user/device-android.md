# pocket-ui for Android

The same shelf, real boxes and instant Continue as an app: keep Android, install one APK.

- **pocket-ui as:** an app (APK)
- **Needs:** Android 8 or newer on a 64-bit ARM device
- **Get it:** [install page: Android](https://pocketui.xyz/install.html#android)

## Good to know

- **Install:** download the APK on your handheld and open it; Android asks once to allow installs from your browser or
  file manager.
- **Your games:** place games inside a `ROMs` folder using one subfolder per console (`ROMs/gba`, `ROMs/snes` …) on internal storage or a microSD
  card, with BIOS files in `ROMs/bios`. pocket-ui scans every `ROMs` folder it finds and leaves your files untouched. Any card format
  works (exFAT, FAT32, ext4, NTFS); if a card has a ROCKNIX games partition, pocket-ui leaves it to ROCKNIX instead of scanning it automatically. If a card has
  no readable games, first-time setup lets you know and offers any games folder it spots for you to pick.
- **Another games folder:** Settings → Games → **Add games**, then **Pick a folder…**, opens Android's folder picker for a folder pocket-ui
  doesn't find by itself, also without access to all files.
- **Made for the pad:** one view for handhelds with a built-in pad or a controller, with full button control; the hints at
  the bottom can be tapped too ([pocket-ui on your Android handheld](android-index.md.inc)).
- **Emulators built in:** Nintendo DS, PSP, Nintendo 64 and Dreamcast start right away. PS2, GameCube, Wii, 3DS, Xbox and
  arcade games start in emulator apps you install yourself, such as ARMSX2, Dolphin, Azahar, hakuX or RetroArch ([Games in other emulator apps](android-mvp.md#games-in-other-emulator-apps)).
- **Updates:** the shelf tells you when a new version is out, or Settings → System → **Updates**
  ([Android updates](updates.md#android)).

## On a TV

pocket-ui runs on Android TV and Google TV boxes with a 64-bit chip (an NVIDIA Shield TV Pro, a Google TV Streamer, most
recent 64-bit boxes). It is in the TV's apps row with its own banner and opens on your shelf.

- **The remote:** arrow keys move, **OK** is A, and **Back** is B. **Hold OK** to open **More actions** for controls a
  remote lacks, such as **Settings**, **Details** and **Quick settings**. Menu or Info acts as X, Play/Pause acts as START,
  and the channel keys page through the shelf.
- **A controller** works just like on a handheld: pair it in Android TV's settings and every button works directly.
- **Picture:** pages keep a safe margin from the TV's edges so nothing gets cropped by overscan, and small text scales up
  slightly for couch viewing. Use your TV's remote for volume.
- **Your games:** put a `ROMs` folder on internal storage or a USB drive, just like on a handheld. Some TV boxes hide the
  "All files access" permission screen; if yours does, grant it once from a computer:
  `adb shell appops set --uid xyz.pocketui.app MANAGE_EXTERNAL_STORAGE allow`.

## Known limits

- Android deletes an app's private data when you uninstall it: make a [save backup](android-mvp.md#save-backup) first (Settings → System → **Save backup**).
- Android still handles notifications, system bars, radios, display colour, sleep, CPU performance, fans and battery rules. Settings → System → Advanced → **Run in background** asks
  Android to let pocket-ui keep working in the background.
- In pocket-ui's built-in player, **Screen frame** includes **Console** and every handheld/TV bezel (no live **Ambient** border glow). **Look** offers every preset Look (no separate Custom Sharpness/Effect split). **Screen orientation** (TATE), **Run-ahead**, **Pixel Path** and Linux HOME shortcuts are pocket-ui OS only.
- Native Android games on the shelf keep their own saves and don't use save states.
- On a TV, play games with a controller: the remote alone moves through the shelf and the menus, not through games.

## More

[Playing](android-playing.md.inc) · [Settings](android-settings.md.inc) · [Android preview, every detail](android-mvp.md) ·
[Image or app?](https://pocketui.xyz/install.html#card-or-app)
