#!/usr/bin/env bash
# Isolated ARM64 AVD. Never reuses another project's emulator image/data.
set -euo pipefail
cd "$(dirname "$0")/../.."
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
NAME="${ANDROID_AVD_NAME:-pocket-android-mvp}"
# 5590: another project's long-running emulator uses 5580 on the build Mac.
PORT="${ANDROID_EMULATOR_PORT:-5590}"
WIDTH="${ANDROID_DISPLAY_WIDTH:-1280}"
HEIGHT="${ANDROID_DISPLAY_HEIGHT:-720}"
DENSITY="${ANDROID_DISPLAY_DENSITY:-240}"
case "$NAME" in *[!a-zA-Z0-9_-]*|'') echo 'Invalid AVD name' >&2; exit 2;; esac
for number in "$PORT" "$WIDTH" "$HEIGHT" "$DENSITY"; do case "$number" in *[!0-9]*|'') exit 2;; esac; done
# The emulator's console port is even, from 5554 to 5682 (adb uses the next one).
{ [ "$PORT" -ge 5554 ] && [ "$PORT" -le 5682 ] && [ $((PORT % 2)) -eq 0 ]; } || { echo "Port $PORT: use an even port from 5554 to 5682" >&2; exit 2; }
# Never start on a port that another emulator already has: adb would talk to that one instead.
ADB="$ANDROID_HOME/platform-tools/adb"
if [ -x "$ADB" ] && "$ADB" devices </dev/null 2>/dev/null | grep -q "^emulator-$PORT[[:space:]]"; then
  echo "Port $PORT: emulator-$PORT is already running (adb devices). Choose another ANDROID_EMULATOR_PORT." >&2; exit 3
fi
for p in "$PORT" "$((PORT + 1))"; do
  if (exec 3<>"/dev/tcp/127.0.0.1/$p") 2>/dev/null; then
    echo "Port $p is in use. Choose another ANDROID_EMULATOR_PORT." >&2; exit 3
  fi
done
export ANDROID_AVD_HOME="$PWD/android/build/avd"
AVD="$ANDROID_AVD_HOME/$NAME.avd"
mkdir -p "$AVD"
cat > "$ANDROID_AVD_HOME/$NAME.ini" <<INI
avd.ini.encoding=UTF-8
path=$AVD
target=android-35
INI
cat > "$AVD/config.ini" <<INI
AvdId=$NAME
avd.ini.displayname=$NAME
abi.type=arm64-v8a
hw.cpu.arch=arm64
hw.cpu.ncore=4
hw.ramSize=2048
hw.lcd.width=$WIDTH
hw.lcd.height=$HEIGHT
hw.lcd.density=$DENSITY
hw.gpu.enabled=yes
hw.gpu.mode=swiftshader
hw.keyboard=yes
hw.mainKeys=no
image.sysdir.1=$ANDROID_HOME/system-images/android-35/google_apis/arm64-v8a/
disk.dataPartition.size=2G
showDeviceFrame=no
tag.id=google_apis
INI
exec "$ANDROID_HOME/emulator/emulator" -avd "$NAME" -port "$PORT" -no-window -no-audio -no-boot-anim -no-snapshot -gpu swiftshader -memory 2048 -cores 4 "$@"
