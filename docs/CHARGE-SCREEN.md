# Charge screen (RG556)

When the RG556 is switched off with a charger plugged in, its bootloader (Unisoc LK) wakes it in charge mode after
about a minute and starts our system with `androidboot.mode=charger`. Before this, pocket-ui OS then started in full,
into the shelf. Now pocket-ui shows only a calm charging screen, as Android does.

## What the player sees

- The battery outline in the middle, filled as far as it is charged (green; red under 15 %), the percentage under it
  and one line: Charging, Charged, Not charging (the charger can't be read as plugged in), or Battery level unknown
  (no battery reading: the figure shows a dash).
- At the bottom: "Hold Power to start". While Power is held a bar fills under it.
- The screen goes dark after 10 s. A short press of Power (or any button, or a touch) shows it again for 10 s; a
  short press of Power while it is lit darkens it at once.
- Power held for 2 s: "Starting…", then pocket-ui starts as usual (the shelf, Wi-Fi back as it was).
- Charger unplugged for 3 s: "Switching off…", and the device switches off again.

## How it works

- `pocket-ui` looks for the mark at its start, in `main`, right after the safe mode check and before anything else is
  read (`charge_screen::wanted_now`). The RG556's kernel uses its built-in command line (`CMDLINE_FORCE`), so the mark
  is read from LK's own arguments in `/proc/device-tree/chosen/bootargs` (as stage 1 logs them, `stage1: lk:`), and
  from `/proc/cmdline` for a kernel that takes LK's line.
- The charge screen is its own small event loop (`src/app_charge.rs`), like safe mode: no game list, covers, theme,
  sound, store, sync or Wi-Fi watchdog; no emulator can start. It holds logind's power-key inhibitor so logind does not
  act on Power itself.
- Wi-Fi: the Wi-Fi radios that are on are blocked through rfkill for the time of the screen (`charge_screen::radio_off`)
  and noted in `/run/pocket-ui-charge-wifi`; the way out (start or power-off) unblocks exactly those
  (`radio_back`). ROCKNIX's `wifi.enabled` in system.cfg is never written, so the next boot has the Wi-Fi as the player
  left it. A file `charge-keep-wifi` in the data folder (`/storage/.config/pocket-ui/`) or `POCKETUI_CHARGE_KEEP_WIFI`
  keeps the Wi-Fi on (device tests over the network). A radio that appears late (its firmware loads after the start)
  is blocked at the next battery read. A watchdog outside pocket-ui that brings Wi-Fi back by itself (the RG556 test
  card's `rg556-wifiwd`) should skip while `/run/pocket-ui-charge-wifi` is there.
- The power key: logind's inhibitor, and ROCKNIX's fake standby switched off (`system.suspend.enable=0`), as the App does;
  otherwise `input_sense` would grab every input device on a Power press.
- The launcher: `/run/pocket-ui-charge-screen` is there while the charge screen runs, so a long charge doesn't make the
  version `known-good` (`run-pocket-ui.sh`, `CHARGE_FILE`).
- Start: the radios come back, `/run/pocket-ui-charge-done` is written and pocket-ui exits 0; the launcher starts it
  again (`run-pocket-ui.sh`, exit 0 after a picture), and that start goes past the charge screen because of the mark.
  Every later start in this boot (Restart pocket-ui, an update) does too; `/run` is empty again at the next boot. No
  reboot is needed: the system that booted for the charger is the normal one.
- Power-off: the radios come back, the wake alarm is disarmed and `shutdown.log` notes it (as every other power-off),
  then `systemctl poweroff` (`POCKETUI_POWEROFF_CMD`) on a thread under the power commands' 60 s limit. If it fails
  or gets no answer, the screen comes back and a charger still gone tries again 3 s later. Power held wins over an
  unplug, and the screen doesn't go dark while Power is down.
- The battery is read every second (`battery::read`: `capacity`, `status`, and the `aw32257` charger's `online`). A
  reading that can't tell the charger never switches the device off.
- Screen dark and lit: the same backlight and panel switch as light sleep (`sleep::Screen`; on the RG556 sway's
  `output * power off/on`).

## Testing

- Host: `cargo test --lib charge_screen` (the rules with the clock passed in, the RG556's supplies, the radios).
- Snapshots: `pocket-ui --snapshot charge[:<percent>|:unknown][:full|:unplugged|:starting|:off|:held] out.png`; the
  states are in `tests/i18n-states.txt`.
- On a computer or the virtual device: `POCKETUI_CHARGE_SCREEN=1` shows the charge screen whatever the bootloader
  said (`0` never shows it); P is Power on a keyboard, the command FIFO's `quit` is Power held.
- On the RG556: see the device checklist in the branch's report (switch off on the charger, wait for LK's charge mode).

## Other devices

The mark is the Android bootloaders' own; no other device we support starts our system with it today. A device whose
bootloader does gets the same screen with no change here.
