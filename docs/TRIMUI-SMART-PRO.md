# TrimUI Smart Pro (experimental)

The Smart Pro is the Brick's sibling: the same chip (Allwinner A133P, PowerVR GE8300), the same TrimUI firmware family (TinaLinux,
kernel 4.9.191, glibc 2.33 from firmware 1.0.4 on), the same way in from a card (`runtrimui.sh` runs the card's `trimui/app/MainUI`).
One TrimUI card for the family ([TRIMUI-BRICK-STANDALONE.md](TRIMUI-BRICK-STANDALONE.md); `pocket-ui-trimui-card-<version>.zip`), one update
channel (the Brick's, `updates/brick/update.json`: existing Bricks ask for that address); what differs is one profile.
Nobody on the project has held a Smart Pro. Everything below comes from public sources (other projects' code read for facts,
TrimUI's firmware notes); About says "experimental", and the project asks owners for feedback.

## Which one it is

`brick_profile::Board` (`Model::Brick(Board)`, the H700 boards' pattern): `Brick`, `SmartPro`, or `BrickPro` (see its linked reference). Everything they share is
`device::brick()`; every difference is a method of `Board`.

| | Brick | Smart Pro |
|---|---|---|
| Found by (start.sh `board`, Rust `board_at`) | fb0 1024 wide, or MainUI says `Trimui Brick`, or nothing says Smart Pro | fb0 1280 wide, else `Trimui Smart Pro` inside `/usr/trimui/bin/MainUI` |
| `POCKETUI_DEVICE` (start.sh) | `brick` | `smartpro` |
| Screen | 1024 × 768, 3.2", 400 ppi | 1280 × 720, 4.96", about 296 ppi |
| Type (`type_scale::brick_base`) | small sizes a step larger | the design's sizes (Body 28 is 2.4 mm there) |
| Canvas (`scaled_layout::logical_size`) | 1024 × 768, native | 1280 × 720, native (since 2026-11-13; before, 1707 × 960 reduced by 3:4: 108 ms a Home frame on an A53, now 4.8 ms) |
| Sticks | none | left ABS_X/Y, right ABS_RX/RY, about ±32767, centre 0, up negative; not clickable |
| 317 / 318 | F1 / F2 | not keys of its own (the pad's Xbox look announces them); pocket-ui makes them L3 / R3 |
| Mute slider (gpio243) | followed by `brick-hw slider-watch` | none: no follower, `BRICK_NO_SLIDER=1` for `volume restore` (gpio243 is something else there; a function switch arrives as EV_SW on the pad) |
| Lights (`/sys/class/led_anim`) | zones `lr m f1 f2`, Settings › Controls › Lights & buttons | rings `l r m`, one `max_scale` for all (the community launcher card, Knulli): `max_scale` and every zone's effect written 0 at start (another community launcher saw the firmware's input daemon raise the scales again on a key press; effects at 0 are what keep the Brick dark), no lights page until someone with a Smart Pro has mapped them |
| Stick power (gpio110, gpio114) | - | set high at start (every other project does) |
| Motor | gpio227 | gpio227, and a voltage first (`POCKETUI_MOTOR_VOLTAGE=500000,2200000`, µV) |
| What the display shows | fb0's page (`pocket-fb` reads it back) | the GPU's layer, not fb0, by other projects' findings: still pictures go through the GPU too (`pocket-fb --picture/--message --gl`) and the bridge trusts the GPU without the read-back (`--gl-trust`) |
| About / first start | played on | "(experimental)", called untested |

The Smart Pro S (TG5050: Allwinner A523, Mali-G57, kernel 5.15, Buildroot) uses its own `smartpros` hardware profile on the same card: it avoids A133P GPIOs, rotates `card0-DSI-1` to landscape, caps the GPU at 600 MHz, maps `/sys/class/backlight/backlight0`, drives the active fan through `cooling_device0`, and uses the A523 mixer and AIC8800D80 radio paths.

The launcher checks the 600 MHz limit before the first splash and stops if it cannot confirm the setting.
The card bounds radio and mixer calls with `brick-hw limit`. A stuck Wi-Fi disconnect gets two seconds before shutdown continues.
The speaker stays muted through sleep and for a quarter of a second after wake, even if headphones are unplugged.

### The GPU on the Smart Pro S

The Smart Pro S has no PowerVR: its Mali-G57 comes with one vendor library, `/usr/lib/libmali.so` (`libmali.so.0`), that exports
EGL, GLES and GBM together. start.sh links `libEGL.so.1`, `libGLESv2.so.2` and `libgbm.so.1` to it in the card's run folder when the
firmware lacks those names, and `src/brick_gbm.rs` opens `libdrm.so.2` and the GBM library at run time (nothing is linked at build time).

- **The screen** (`pocket-fb --gl --gl-window gbm --gl-trust`, `brick-egl --probe --window gbm --size 1280x720`): DRM/KMS on
  `/dev/dri/card0`. After start.sh writes `1` to `card0-DSI-1/rotate` and `force_rotate`, the panel's mode is 1280 x 720 landscape,
  so no picture is turned. The connector, CRTC and mode are asked once when the display opens: this firmware's panel driver leaks a
  kernel mode structure on every connector query, so the frame loop never asks again. EGL's display comes from
  `eglGetPlatformDisplayEXT(EGL_PLATFORM_GBM_KHR)` (found through `eglGetProcAddress`, the library does not export the name), and
  the config is the one whose native visual is the surface's format (`XR24`, else `AR24`). Each frame: `eglSwapBuffers`, lock the GBM
  front buffer, its DRM framebuffer (made once per buffer and removed with it), the mode set on the first frame and a page flip with
  its event after that, then the buffer shown before goes back. A flip the kernel refuses as busy or invalid sets the mode again
  (after a resume). If the event is missing for 500 ms, both buffers stay locked until teardown and the bridge switches to fb0.
  A portrait mode (the panel not turned) is refused, and so is a failed probe: the bridge then copies to fb0.
- **Native ports** need the display's master role: `pocket_port begin` gives ours up, `pocket_port end` (or the port's end) takes it
  back and the next frame sets the mode.
- **3D cores** read back as on the Brick, on an EGL context of their own on a GBM device of the render node `/dev/dri/renderD128`
  (`brick_gles::offscreen_window`; the card node without its master role when there is no render node), with a pbuffer or, where the
  driver has none, no surface at all. The core draws into our framebuffer either way. They never compete with the bridge for the
  display. The direct way stays off there until it is measured on a device. PowerVR's texture clearing for the N64 core is off on Mali.
- **The A133P boards** keep PowerVR's Null WSI (`--gl-window null`) exactly as before.

## Firmware

Smart Pro firmware 1.0.0 to 1.0.3 has glibc 2.29: none of our programs load, not even the one that paints the failure pictures.
start.sh asks `pocket-ui --version` and, when the loader names GLIBC, writes `pocket-ui/logs/FIRMWARE-TOO-OLD.txt` and stops. The
card's `pocket-ui/README.txt` says it: firmware 1.1.1 (1.0.4 at least); the site should too.

## Feedback: Report a problem

No mode of its own: Settings › System › About › Report a problem, as everywhere. On a board the project has not played on (the
Smart Pro) its `system.txt` ends with `[input_devices]` (`/proc/bus/input/devices`: the pad's name and ids) and `[boot_log]` (the
last 60 lines of the card's `boot.log`: the board start.sh found, the GPU's answer). A Brick's report is as it was
(`brick_profile::report_section`).

## Tests

- `brick_profile` unit tests: detection (fb0, then MainUI, else the Brick), the profile, the report's section; the Brick's answers
  unchanged.
- `scripts/test-brick-card.sh` 5s, 5u, 5v: the card on a Smart Pro (device, no slider, stick rails), by MainUI's name, a Smart Pro
  S (profile and slider selection), firmware too old.
- `tests/brick_settings_walk.rs` at 1280 × 720 as `smartpro`, painted natively: its name, its sticks and none of the Brick's
  keys, and text that fits: no cut line or overlap that neither the same page at 1280 × 960 nor the Brick's 1024 × 768 has too
  (what they share, a long Spanish explanation at Large, "Game Boy Adv…" in a tile or About's help at Large on a short screen,
  is the layout's own).
- `tests/nav_explorer.rs` `*_on_the_smart_pro` (in the merge gate, `scripts/gate.sh`): every row reachable with the D-pad, B goes
  back, honest hints, in Settings, the overlays and the first start.
- The Brick's renders are byte-identical to main's (every state of `tests/i18n-states.txt` in two variants, SMART-PRO.md).
- `brick_gbm` unit tests (Smart Pro S): the route is the connected DSI connector, its preferred mode and a CRTC its encoder can
  drive, one forced connector probe per open; a portrait mode is refused; the EGL config is the one whose native visual is the GBM format; the
  mode is set on the first frame and flipped after, one DRM framebuffer per GBM buffer, the buffer before released after the next is
  shown, a busy flip sets the mode instead, a port's display hand-over. `scripts/test-smartpros.py`: the card's scripts on a
  synthetic Smart Pro S (mixer, speaker and headphones, suspend, Wi-Fi, Bluetooth, fan, lights, GPU start-up) and that no A133P GPIO
  is ever written there.

## Open until a Smart Pro has booted the card

Whether our GPU way shows a picture there; the real stick ranges (and the right stick's axis order, which one source gives the
other way round); the ring zones; what the function switch should do; the motor's feel; battery, mixer and the backlight's lowest
useful value (other projects use 4 of 255 there, the Brick 1).

The same card also has [experimental Brick Pro support](TRIMUI-BRICK-PRO.md). It shares the Brick screen and the Smart Pro analog-input path; both Pro stick profiles still need hardware confirmation.
