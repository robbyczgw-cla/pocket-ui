# PaperPlaneOS

> **Pre-alpha. Use at your own risk. No warranty.** Flashing erases the entire microSD card. Use a spare card and back up
> your games and saves first.

Preview 4 runs **pocket-ui 1.1.0-beta.1** on **PaperPlaneOS 0.2.0** for 11 Anbernic H700 handhelds. Pick a game from your
shelf and choose **Continue** to pick up where you left off. On supported games, turn the case over to see your progress.

- **Edition:** Standalone pre-alpha SD card image (one image per model).
- **Status:** Pre-alpha. Preview 4 has only been tested on the **RG35XX Plus**; the other 10 models are untested.
- **Get it:** [PaperPlaneOS preview page](https://pocketui.xyz/paperplane) ·
  [Preview 4 on GitHub](https://github.com/robbyczgw-cla/pocket-ui/releases/tag/paperplane-preview-4). Want a regular
  daily-driver release for these handhelds? See [Anbernic H700](device-anbernic-h700.md).

## Supported handhelds

Match the code in the image filename on the
[Preview 4 release page](https://github.com/robbyczgw-cla/pocket-ui/releases/tag/paperplane-preview-4) to your handheld.

| Model | Filename code | Notes |
|---|---|---|
| RG35XX Plus | `rg35xx-plus` | Tested |
| RG35XX SP | `rg35xx-sp` | Untested |
| RG-SP | `rg-sp` | Untested |
| RG28XX | `rg28xx` | No Wi-Fi or Bluetooth; untested |
| RG34XX | `rg34xx` | Untested |
| RG34XX SP | `rg34xx-sp` | Untested |
| RG35XX H | `rg35xx-h` | Untested |
| RG35XX Pro | `rg35xx-pro` | Untested |
| RG40XX H | `rg40xxh` | Untested |
| RG40XX V | `rg40xxv` | Untested |
| RG CubeXX | `rgcubexx` | Untested |

The **RG28XX** has no Wi-Fi or Bluetooth, so online features are not available on it. Your stock card stays untouched:
power off and put your original card back in to return to stock.

## Install

1. Download the image for your model from the
   [Preview 4 release page](https://github.com/robbyczgw-cla/pocket-ui/releases/tag/paperplane-preview-4) and flash it
   to a spare microSD card with balenaEtcher or Raspberry Pi Imager. Boot once so PaperPlaneOS creates the `GAMES`
   partition.
2. On `GAMES`, copy games into their system folders (such as `Roms/snes`) and BIOS files into `Roms/bios`. On Wi-Fi
   models you can also upload games from a browser through Settings → Connections → **Web companion**
   ([Web companion](web-companion.md)).
3. For box art, connect to Wi-Fi and turn on **ScreenScraper** in Settings → Games → **Box art & downloads**
   ([Box art & downloads](extras.md)). For games on your own server, open Settings → Games → **RomM**
   ([RomM](romm.md)).

## What works

- **Quick start on the RG35XX Plus:** In our recordings, the shelf appeared about 3.7 seconds after pressing power
  (2.67 seconds median from kernel start).
- **12 built-in emulator cores:** NES, Famicom Disk System, SNES, Game Boy, Game Boy Color, Game Boy Advance, N64,
  Master System, Mega Drive, Game Gear, Sega CD, 32X, Dreamcast and PlayStation. N64 and Dreamcast games can run more
  smoothly on the RG35XX Plus. Demanding 3D games can still slow down.
- **Shelf, Continue and browsing:** Browse in **Cabinet**, **Shelf**, **Easy** or **Split**, use **Lens** to find a game
  that fits your mood, and earn **RetroAchievements** on Wi-Fi models. On 640×480 screens, Settings → Look → **Text size** →
  **Large** makes on-screen hints bigger.
- **Sleep and wake:** Tested on the RG35XX Plus both on the shelf and during a game.
- **Syncthing (Wi-Fi models):** Settings → Connections → **Syncthing** keeps your saves and save states in sync across
  devices and pauses while you play or restore saves ([Sync](sync.md)).
- **Time zone:** Choose your time zone on any of the 11 models under Settings → System → Advanced → **Time**.

## Remote access

On Wi-Fi models, Settings → Connections includes **Remote access (SSH)** and **Tailscale** (neither is available on the
RG28XX).

- **Remote access (SSH):** Off by default and turns off again when you restart. Connect to Wi-Fi first, then open
  Settings → Connections → **Remote access (SSH)** and press **A** to turn it on. pocket-ui generates a fresh
  26-character password in memory for that session and shows `ssh root@<ip>` (user `root`, port `22`). Press **X** to
  show the password; it hides itself after 60 seconds, if the handheld sleeps, or if you open another screen, and
  screenshots are blocked while it is visible. Only turn SSH on over a Wi-Fi network you trust, because anyone with the
  password has full access to the handheld.
- **Tailscale:** Settings → Connections → **Tailscale** connects to your private tailnet using an on-screen QR code or
  an auth key ([Tailscale](remote.md)). We tested Tailscale up to the QR code.

## What's missing

- A built-in **Nintendo DS** emulator.
- On-device updates. To update, back up your games and saves before flashing a new image.
- Loading games from a second microSD card (TF2).
- Setting the clock by hand (you can choose a time zone, not set the time manually).
- PortMaster, the official PICO-8 app and Pocket Media.
- Stick lighting and USB-C audio.
- **Not verified on hardware:** Only the **RG35XX Plus** has been tested. HDMI output and Bluetooth accessories have not
  been verified on the handheld, and Tailscale has only been tested up to the QR code.

## More

PaperPlaneOS is an independent project by ForgedB ([PaperPlaneOS on GitHub](https://github.com/PaperPlaneOS/paperplane)).
If you try another H700 model, let us know which one and whether the screen and controls work as expected.

[Anbernic H700](device-anbernic-h700.md) · [Web companion](web-companion.md) · [Sync](sync.md) ·
[Tailscale](remote.md) · [Report a problem](troubleshooting.md#report-a-problem) ·
[Discord](https://discord.gg/sDqUV4M49g)
