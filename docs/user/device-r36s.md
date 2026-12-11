# R36S and R36XX

There are two ways to run pocket-ui on the R36S: the **dedicated R36S pocket-ui card**, which reads games straight from
your original card, or the **pocket-ui beta for dArkOS**, launched from Ports on your existing dArkOS card.

- **Edition:** Dedicated SD card image, or pocket-ui beta for dArkOS
- **Status:** Both are in Beta. The SD card image supports genuine R36S handhelds and the R36XX; other clones are not
  covered yet.
- **Get it:** [The R36S card](https://pocketui.xyz/install.html#r36s) ·
  [pocket-ui beta for dArkOS](https://pocketui.xyz/install.html#darkos)
- **Card or pocket-ui beta for dArkOS?** Compare both options side by side:
  [Which one is for you?](coming-from.md#which-one-is-for-you)

## The R36S card

- **Two slots, nothing copied:** Put the pocket-ui card in **TF1** and your original card (or dArkOS card) in **TF2**.
  Your games, BIOS files and box art appear as they are, and the only files written to TF2 are your game saves
  ([Coming from dArkOS](coming-from.md#coming-from-darkos-or-an-r36s-stock-card)).
- **First boot:** Takes up to 10 minutes with one or two automatic restarts, so leave the buttons alone until it
  finishes.
- **Pause menu:** Press the **FN** key to open the pause menu.
- **No Wi-Fi needed:** Copy games from a computer, update with a single zip file on the games card
  ([No Wi-Fi? Update from the card](updates.md#no-wi-fi-update-from-the-card)), and add box art and PortMaster games
  from a computer too ([Without Wi-Fi](extras.md#without-wi-fi),
  [PortMaster games without Wi-Fi](extras.md#portmaster-games-without-wi-fi)).
- **Black screen after 10 minutes?** Newer screen revisions need one extra display file, which pocket-ui normally reads
  from your original card in TF2. If you do not have that card, check the R36S board table (including R36XX V21) to see
  which file to try first: [R36S screens](other-handhelds.md#r36s-beta).
- **What it plays:** Game Boy, Super Nintendo, Nintendo DS and PlayStation ran at full speed in our tests, and Continue
  resumes in about 2 seconds. N64 can take up to a minute to launch, and performance varies by game.
- **Battery stuck at 0% (or reading wrong)?** Go to Settings → System → Battery and press X for **Reset reading**
  ([Battery](settings-system.md#battery)). The R36S powers off; turn it back on and charge it to full once.
- **Back to stock:** Power off and put your original card back in TF1.

## pocket-ui beta for dArkOS

- **Install:** Unzip the download into the `ports` folder on your games card (EASYROMS, or your second card). In dArkOS,
  run Start → Game settings → Update gamelists, then launch Ports → pocket-ui. dArkOS and your games stay untouched.
- **Where it runs:** 640×480 dArkOS handhelds, including the R36S. The 720×720 models (R36S Plus, R36 Max and R36
  Ultra) run it as a beta too, but we haven't tried it on one yet. Please tell us how it goes.
- **Pause menu:** Press **FN**, or **R3** (press the right stick) on a model without an FN key.
- **What dArkOS handles:** Bluetooth, Remote access (SSH) and Time stay managed in dArkOS itself, and Wi-Fi shows
  dArkOS's active connection. Tailscale, Sync, RomM and Screen frames are not included in this beta
  ([Settings](settings.md)), and RetroArch keeps its own hotkeys.
- **Returning to dArkOS:** Choose **Back to EmulationStation** in Quick settings or Settings → System
  ([Quick settings](quick-settings.md)).
- **Updates:** Update over Wi-Fi in Settings → System → **Updates**, or place the dArkOS update zip on EASYROMS
  ([Updates](updates.md#no-wi-fi-update-from-the-card)).
- **Uninstall:** Delete `pocket-ui.sh` and the `pocket-ui` folder.
- **Need help?** pocket-ui is not made by the dArkOS team. Send bug reports to us along with the logs from
  `ports/pocket-ui/logs`.

## Known limits

- The dedicated card does not cover other R36S clones yet. If you have another board revision or a clone, keeping your
  original card in TF2 is the safest way to get a working display.
- The screen file listed in the board table is our best match, not a guarantee.
- On the 720×720 models (R36S Plus, Max and Ultra) pocket-ui beta for dArkOS hasn't been tested on real hardware yet.
  The dedicated R36S card doesn't support them.

## More

[Coming from dArkOS or an R36S stock card](coming-from.md#coming-from-darkos-or-an-r36s-stock-card) ·
[Report a problem](troubleshooting.md#report-a-problem) · reports welcome in #testers on
[Discord](https://discord.gg/sDqUV4M49g)
