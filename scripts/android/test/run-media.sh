#!/bin/bash
# Pocket Media on Android: its rules on the JVM (what starts and stops the sound, jumps, files, the picture service), and, when
# an Android SDK is found, the whole app's Java compiled against android.jar as build-apk.sh does it, with the manifest checked.
# The classes under test name Android's own in their fields, so the tests need android.jar too; none of its code runs.
# Usage: scripts/android/test/run-media.sh [--if-available]
set -euo pipefail
cd "$(dirname "$0")/../../.."
. scripts/android/test/jvm-env.sh
reader_require_jvm "${1:-}"
sdk=""
for at in "${ANDROID_HOME:-}" "${ANDROID_SDK_ROOT:-}" "$HOME/Android/Sdk" "$HOME/Library/Android/sdk"; do
  if [ -n "$at" ] && [ -f "$at/platforms/android-35/android.jar" ]; then sdk=$at; break; fi
done
if [ -z "$sdk" ]; then
  echo 'android.jar (API 35) not found: the media rules were NOT executed.' >&2
  if [ "${1:-}" = --if-available ]; then exit 77; fi
  exit 1
fi
jar=$sdk/platforms/android-35/android.jar
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
mkdir "$out/gen" "$out/app" "$out/tests"
tools=$(ls -d "$sdk"/build-tools/*/ | sort -V | tail -n 1)
"$tools/aapt" package -f -m -J "$out/gen" -M android/AndroidManifest.xml -S android/res -I "$jar"
sources=(android/java/xyz/pocketui/app/*.java "$out/gen/xyz/pocketui/app/R.java" android/java/moe/shizuku/server/*.java android/java/moe/shizuku/api/*.java)
javac --release 8 -encoding UTF-8 -nowarn -Xlint:-options -classpath "$jar" -d "$out/app" "${sources[@]}" 2>&1 | { grep -v '^Note:' || true; }
echo "the app's Java and its manifest compile against $(basename "$(dirname "$jar")")"
javac --release 8 -encoding UTF-8 -Xlint:all,-options,-classfile -Werror -classpath "$out/app:$jar" -d "$out/tests" \
  scripts/android/test/{MediaCoreTest,MediaFilesTest,MediaSurfaceTest,MediaProbeTest}.java
for test in MediaCoreTest MediaSurfaceTest MediaFilesTest MediaProbeTest; do
  java -Xmx128m -cp "$out/tests:$out/app:$jar" "xyz.pocketui.app.$test"
done
