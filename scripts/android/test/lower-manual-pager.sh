#!/bin/bash
# The lower screen companion (LowerManualView): its rules on the JVM (LowerManualPagerTest), and, when an Android
# SDK is found, the view compiled against android.jar the way build-apk.sh compiles the app (Java 8, API 35).
# Usage: scripts/android/test/lower-manual-pager.sh [--if-available]
set -euo pipefail
cd "$(dirname "$0")/../../.."
. scripts/android/test/jvm-env.sh
reader_require_jvm "${1:-}"
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
javac --release 8 -encoding UTF-8 -Xlint:all,-options -Werror -d "$out/rules" \
  android/java/xyz/pocketui/app/LowerManualPager.java scripts/android/test/LowerManualPagerTest.java
java -Xmx128m -cp "$out/rules" xyz.pocketui.app.LowerManualPagerTest
jar=""
for sdk in "${ANDROID_HOME:-}" "${ANDROID_SDK_ROOT:-}" "$HOME/Android/Sdk" "$HOME/Library/Android/sdk"; do
  if [ -n "$sdk" ] && [ -f "$sdk/platforms/android-35/android.jar" ]; then jar="$sdk/platforms/android-35/android.jar"; break; fi
done
if [ -z "$jar" ]; then
  echo 'android.jar (API 35) not found: LowerManualView was NOT compiled.' >&2
  exit 0
fi
javac --release 8 -encoding UTF-8 -Xlint:all,-options -Werror -classpath "$jar" -d "$out/view" \
  android/java/xyz/pocketui/app/LowerManualPager.java android/java/xyz/pocketui/app/LowerManualView.java
echo "LowerManualView compiles against $(basename "$(dirname "$jar")")"
