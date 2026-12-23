# pocket-ui mini's device settings (sh syntax). Every line is off: the defaults fit the Mini Flip, the Mini Plus and
# the Mini v4. To change one, copy this file to config.sh in the same folder and change the line there, then start the
# app again (no new build): launch.sh reads config.sh at every start. A new version unzipped on top, or an update,
# brings only this example and keeps your config.sh. All
# settings and their meaning: mini/src/config.rs. What the handheld really has is in
# <card>/.pocket-mini/log/pocket-mini.log right after every start (lines "fb", "picture", "input", "wi-fi").
#
# The framebuffer and its picture
#export POCKET_MINI_FB=/dev/fb0
#export POCKET_MINI_ROTATE=180          # 0 if the shelf stands on its head
#export POCKET_MINI_X=auto              # e.g. 2 or 1 if a 752-wide mode cuts the shelf's left edge
#export POCKET_MINI_Y=auto
#export POCKET_MINI_PAGES=auto          # 1 if the picture flickers or stays old (no page flipping)
#export POCKET_MINI_VSYNC=auto          # auto: flip on the vertical blank; pan, after, before: that order; 0: never
#export POCKET_MINI_ORDER=auto          # rgba if red and blue are swapped
#
# Buttons
#export POCKET_MINI_INPUT=/dev/input/event0    # "all", or e.g. /dev/input/event0,/dev/input/event1
#export POCKET_MINI_KEYS=                      # e.g. A=57,B=29,Menu=1 (codes from: pocket-mini keys)
#export POCKET_MINI_MENU=release               # press: MENU acts at once (then MENU+arrows also move the shelf)
#
# Starting games
#export POCKET_MINI_HANDOVER=auto       # allium: always Allium's game info; bare: never (see mini/src/launch.rs)
#export POCKET_MINI_DRY=0               # 1: a game is not started, only written to the log
#export POCKET_MINI_SCENE_MS=16         # the insert scene: 60 FPS default (16 ms; 33: 30 FPS)
#
# Sound (Settings -> Sounds switches the UI sounds)
# The sounds play in their own small process: direct audioserver FIFOs first when present (no preload needed), then
# libpadsp when the handheld has it, then plain /dev/dsp; when none works they stay off (one log line says which way plays).
#export POCKET_MINI_SOUND_PRELOAD=      # unset: audioserver FIFO, then libpadsp, then plain; 0: only plain /dev/dsp; 1 or a library path: that, then plain
#export POCKET_MINI_DSP=/dev/dsp
#
# Log
#export POCKET_MINI_FRAMES=1            # paint/present times and memory every 30 frames
#export POCKET_MINI_TRACE=0             # 1: every button event
