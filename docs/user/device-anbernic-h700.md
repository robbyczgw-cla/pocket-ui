# Anbernic H700

Anbernic handhelds powered by the H700 chip: **RG35XX** (Plus, SP, H, Pro, 2024), **RG28XX**, **RG40XX** (H, V),
**RG34XX**, **RG34XX-SP**, **RG CubeXX** and **RG-SP**. Each model has its own ready-to-flash SD card image.

- **Edition:** SD card image (one per model)
- **Status:** Played on for the RG35XX Plus and SP. The other models use the same chip with a layout tuned for their
  screens, though they have not been tested on real hardware yet.
- **Get it:** [Install page: pick your Anbernic](https://pocketui.xyz/install.html#anbernic). Already on ROCKNIX? The
  [Ports installer](https://pocketui.xyz/install.html#way-1) adds pocket-ui to your existing card.

## Good to know

- **Your stock card stays safe:** Insert the pocket-ui card into the first slot (TF1). To go back to stock, power off
  and put your original card back in.
- **Garbled, shifted or black screen?** Some models offer a second image next to the main download for a newer display
  panel or DDR3 memory.
- **Model specs:** Screen size, Wi-Fi, analog sticks, lid behavior and LEDs for every model are listed in
  [Anbernic H700 handhelds](other-handhelds.md#anbernic-h700-handhelds). All H700 models have 1 GB of RAM, no
  touchscreen and no fan, so fan controls are hidden (Performance in Settings and Speed & rumble in Options).
- **No Wi-Fi on the RG28XX and RG35XX 2024:** On a 16 GB or larger card, first boot creates a **GAMES** drive that opens
  on your computer like a USB stick ([The GAMES drive](games-drive.md)). You can update with a single zip file on the
  card ([No Wi-Fi? Update from the card](updates.md#no-wi-fi-update-from-the-card)) and add box art from a computer
  ([Without Wi-Fi](extras.md#without-wi-fi)).
- **Second SD card slot:** Every H700 model has a second slot. Insert a card with a `roms` folder in TF2 and its games
  appear within seconds ([Second card](copy-games.md#with-a-second-sd-card)).
- **What it plays:** Everything from NES through PlayStation, N64, Dreamcast, DS and PSP. N64 and Dreamcast run on
  ROCKNIX's emulators, while DS (DSperate) and PSP (PPSSPP) run in pocket-ui's own player. PS2, GameCube, Wii and 3DS
  are not supported on H700 ([Game Boy Advance on H700](systems.md#game-boy-advance-on-h700)).
- **Small screen?** Set Settings → Look → Text size → **Large** for bigger on-screen hints on 640×480 displays.
- **Sleep and auto-off:** Anbernic H700 handhelds use a lighter sleep mode (`s2idle`) where available to help prevent black
  screens on wake. This can use more battery while asleep than deep sleep, so turn on **Switch off after sleeping** under
  Settings → System → [Sleep & power](quick-settings.md#sleep--power-settings) for longer breaks. Timed auto-off alarms
  fire reliably while asleep in this mode.
- **RGB lights:** The RG40XX and RG CubeXX stick LED rings remain under ROCKNIX's control.

## Known limits

- The original RG35XX (2023, without "Plus" or "2024" on the back) is not supported.
- Skip ROCKNIX's built-in online updates and always update through pocket-ui ([Updates](updates.md)).
- A few PortMaster games require symlinks, which the exFAT **GAMES** drive does not support.
- On a TV over HDMI the picture fills the TV at 1280 x 720, but the sound stays on the handheld's speaker or headphones ([Playing on a TV](playing.md#playing-on-a-tv)).

## More

[What works, what is hidden](other-handhelds.md#what-works-what-is-hidden) ·
[A second card for your games](https://pocketui.xyz/install.html#second-card) ·
[Coming from another system](coming-from.md) · [Report a problem](troubleshooting.md#report-a-problem)
