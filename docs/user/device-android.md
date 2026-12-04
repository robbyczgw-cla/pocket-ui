# pocket-ui for Android

The same shelf, real boxes and instant Continue as an app: keep Android, install one APK.

- **pocket-ui as:** an app (APK)
- **Needs:** Android 8 or newer on a 64-bit ARM device
- **Get it:** [install page: Android](https://pocketui.xyz/install.html#android)

## Good to know

- **Install:** download the APK on your handheld and open it; Android asks once to allow installs from your browser or
  file manager.
- **Your games:** a `ROMs` folder with one folder per system (`ROMs/gba`, `ROMs/snes` …) on internal storage or your SD
  card, BIOS files in `ROMs/bios`. pocket-ui finds every `ROMs` folder and leaves your files where they are.
- **Made for the pad:** the app opens in Handheld view (on phones too), with full button control
  ([pocket-ui on your Android handheld](android-index.md.inc)).
- **Emulators built in:** Nintendo DS, PSP, Nintendo 64 and Dreamcast start right away. PS2, GameCube, Wii and 3DS start in
  emulator apps such as ARMSX2, NetherSX2, Dolphin or Azahar ([Games in other emulator apps](android-mvp.md#games-in-other-emulator-apps)).
- **Updates:** the shelf tells you when a new version is out, or Settings → System → **Updates**
  ([Android updates](updates.md#android)).

## On a TV

pocket-ui runs on Android TV and Google TV boxes with a 64-bit chip (an NVIDIA Shield TV Pro, a Google TV Streamer, most
recent 64-bit boxes). It is in the TV's apps row with its own banner and opens on your shelf.

- **The remote:** the arrows move, **OK** is A, **Back** is B. **Hold OK** for **More actions**: everything the page
  offers on the buttons a remote doesn't have, like **Settings**, **Details** and **Quick settings**. Menu or Info is
  X, Play/Pause is START, the channel keys page through the shelf.
- **A controller** works as on a handheld: pair it in Android TV's settings, then every button works directly.
- **Picture:** pages keep a small margin from the TV's edges, so nothing is cut off on TVs that zoom the picture a
  little, and small text is a little larger for the sofa. The TV's own remote sets the volume.
- **Your games:** a `ROMs` folder on the box or a USB drive, as on a handheld. Some TV boxes have no page to allow "All
  files access"; then it can be allowed once from a computer:
  `adb shell appops set --uid xyz.pocketui.app MANAGE_EXTERNAL_STORAGE allow`.

## Known limits

- Android deletes an app's private data when you uninstall it: make a [save backup](android-mvp.md#save-backup) first (Settings → System → **Save backup**).
- Android still handles notifications, system bars and battery rules. Settings → System → **Run in background** asks
  Android to let pocket-ui keep working in the background.
- Native Android games on the shelf keep their own saves and don't use save states.
- On a TV, play games with a controller: the remote alone moves through the shelf and the menus, not through games.

## More

[Playing](android-playing.md.inc) · [Settings](android-settings.md.inc) · [Android preview, every detail](android-mvp.md) ·
[Image or app?](https://pocketui.xyz/install.html#card-or-app)
