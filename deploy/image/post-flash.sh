# pocket-ui SD image: pocket-ui's picture from the first moment, without ROCKNIX's logo. On the FAT partition as
# /flash/post-flash.sh (scripts/make-image.sh, scripts/image/build.sh).
#
# ROCKNIX's initramfs sources this file at every boot right after mounting /flash (init, mount_flash(): "if [ -f
# /flash/post-flash.sh ]"), before it calls load_splash. The image is based on ROCKNIX but is not ROCKNIX, so it
# must not greet you with ROCKNIX's branding.
#
# 1. The early picture (docs/BOOT-SPLASH.md, "The early picture"): pocket-ui-splash/pocket-splash-early draws
#    pocket-ui's start picture with the handheld's name (pocket-ui-splash/*.rle, made by src/splash.rs) right here,
#    seconds before systemd starts pocket-splash. It puts the console in graphics mode, so no text is drawn over it. When
#    it is on the screen, /run/pocket-splash-early tells pocket-splash (the same picture, full strength, no fade in from
#    black: no blink). No frame buffer yet (SM8250: the display driver binds after the initramfs), no folder, or any
#    failure: no picture, and the start shows the text below as before.
# 2. load_splash: ROCKNIX's own (tag 20261001) without /usr/bin/rocknix-splash, which draws the ROCKNIX logo. With the
#    early picture it shows nothing more, but the first start's line on a card not set up yet (/storage/.configured,
#    as pocket-splash decides); before a system update ROCKNIX installs next (check_update shows its progress as text)
#    the console goes back to text.
# 3. When the start fails in the initramfs (ROCKNIX's debug shell, or "Unable to find ..., powering off"), the console
#    goes back to text first, so its message shows instead of a still picture.
#
# Runs in the initramfs: BusyBox ash (also tested with bash and dash; ROCKNIX's initramfs ash has no `command` builtin), no
# `set -e`. PU_FLASH, PU_RUN, PU_STORAGE and PU_BUSYBOX are for the tests only. Tests: deploy/image/test-early-splash.sh
# (with EARLY_SPLASH_ROOT: inside a card's own initramfs), deploy/image/test-hooks.sh.

pu_splash_dir=${PU_FLASH:-/flash}/pocket-ui-splash
pu_splash_marker=${PU_RUN:-/run}/pocket-splash-early
# The turn the picture was drawn with (the program prints it), for the first start's note over it: a plain file, so a
# draw stuck in the kernel cannot hold a pipe open and stop the start.
pu_splash_turnfile=${PU_RUN:-/run}/pocket-splash-early.turn
pu_splash_on=
pu_splash_out=
pu_splash_turn=

pu_nap() { usleep 50000 2>&- || sleep 0.05 2>&- || sleep 1; }

# The program: on /flash, or below /sysroot once init has moved /flash into the system (its last checks, prepare_sysroot).
pu_splash_bin() {
  for pu_b in "$pu_splash_dir/pocket-splash-early" "${PU_SYSROOT:-/sysroot}$pu_splash_dir/pocket-splash-early"; do
    [ -x "$pu_b" ] && { echo "$pu_b"; return 0; }
  done
  return 1
}

# Runs the program in the background and waits about two seconds at most (it needs a few milliseconds): a frame buffer or
# card that hangs never holds up the start. Its exit code, or 124 when it was still running (then it is killed, so it cannot
# change the screen later). No redirections to /dev: after init's last `mount --move /dev` a redirection to /dev/null
# would fail and the command would not run at all; `2>&-` (stderr closed) needs no file.
pu_splash_run() {
  pu_b=$(pu_splash_bin) || return 1
  # pu_splash_out: where its output goes (only when that file can be written: a failed redirection would not run it).
  if [ -n "$pu_splash_out" ] && ( : >"$pu_splash_out" ) 2>&-; then
    "$pu_b" "$@" >"$pu_splash_out" &
  else
    "$pu_b" "$@" &
  fi
  pu_pid=$!
  pu_t=0
  while kill -0 "$pu_pid" 2>&-; do
    if [ "$pu_t" -ge 40 ]; then
      kill -9 "$pu_pid" 2>&-
      return 124
    fi
    pu_nap
    pu_t=$((pu_t + 1))
  done
  wait "$pu_pid"
}

pu_early_splash() {
  [ -x "$pu_splash_dir/pocket-splash-early" ] || return 0
  pu_splash_out=$pu_splash_turnfile
  pu_splash_run "$pu_splash_dir"
  pu_rc=$?
  pu_splash_out=
  if [ "$pu_rc" = 124 ]; then
    # Killed after it may have put the console into graphics mode: back to text, so ROCKNIX's lines still show.
    pu_splash_run --text
  elif [ "$pu_rc" = 0 ]; then
    pu_splash_on=1
    # A regular file the program has finished writing: cat cannot wait here.
    pu_splash_turn=$(cat "$pu_splash_turnfile" 2>&-)
    # When it was drawn (seconds since power on, for pocket-splash's log line). In a subshell: a failed redirection would
    # end init's own shell.
    ( cat /proc/uptime >"$pu_splash_marker" ) 2>&-
  fi
}

# The console back to text mode: its buffered lines show again (ROCKNIX's message, the progress of an update). The state is
# cleared only when that worked, so a later call tries again.
pu_splash_text() {
  [ "$pu_splash_on" = 1 ] || return 0
  rm -f "$pu_splash_marker" 2>&-
  pu_splash_run --text && pu_splash_on=
}

# A system update ROCKNIX's check_update acts on at this start (its own rules: a *.tar, *.img.gz or *.img, or KERNEL with
# SYSTEM; without one it returns before anything else; mount-storage.sh has moved away what pocket-ui did not approve).
pu_update_waiting() {
  pu_u=${PU_STORAGE:-/storage}/.update
  for pu_f in "$pu_u"/*.tar "$pu_u"/*.img.gz "$pu_u"/*.img; do
    [ -f "$pu_f" ] && return 0
  done
  [ -f "$pu_u/KERNEL" ] && [ -f "$pu_u/SYSTEM" ]
}

load_splash() {
  if [ "$pu_splash_on" = 1 ]; then
    if pu_update_waiting; then
      pu_splash_text
    else
      [ -f "${PU_STORAGE:-/storage}/.configured" ] || pu_splash_run --note "$pu_splash_dir" ${pu_splash_turn:+"$pu_splash_turn"}
      return 0
    fi
  fi
  echo -en "\033[1000H\033[2Kpocket-ui, based on ROCKNIX\n$(cat /sysroot/etc/issue)\n\n" >/dev/console
  if [ -f "/storage/.configured" ]; then
    echo -ne "\033[1000H\033[2K==> Loading, please wait..." >/dev/console
  else
    echo -ne "\033[1000H\033[2K==> Initializing, please wait..." >/dev/console
  fi
}

# ROCKNIX's debug_shell (tag 20261001, the same in 20261101), the console in text mode first: init's error() calls it.
debug_shell() {
  pu_splash_text
  echo "### Starting debugging shell for boot step: ${BOOT_STEP}... type  exit  to quit ###"
  showcursor
  setsid cttyhack sh
}

# init's mount_common says "Unable to find ..., powering off" on the console, then powers off: show it for a moment first.
# BusyBox's own poweroff, named in full as init does for its applets: the initramfs's ash has no `command` builtin.
poweroff() {
  if [ "$pu_splash_on" = 1 ]; then
    pu_splash_text
    sleep 3
  fi
  ${PU_BUSYBOX:-/usr/bin/busybox} poweroff "$@"
}

pu_early_splash
