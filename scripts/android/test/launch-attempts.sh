#!/bin/bash
# A game's start in Java (PocketBase.LaunchAttempts, launchPath, launchApp, launchGame, launchGameApp) and Android's folder
# picker (chooseFolderAt, onActivityResult, scanLibrary; FolderPickTest): the app's own classes,
# compiled against android.jar as build-apk.sh does it, run on the JVM with a UI thread and an Android of the test's.
# Usage: scripts/android/test/launch-attempts.sh [--if-available]
set -euo pipefail
cd "$(dirname "$0")/../../.."
. scripts/android/test/jvm-env.sh
reader_require_jvm "${1:-}"
jar=""
for sdk in "${ANDROID_HOME:-}" "${ANDROID_SDK_ROOT:-}" "$HOME/Android/Sdk" "$HOME/Library/Android/sdk"; do
  if [ -n "$sdk" ] && [ -f "$sdk/platforms/android-35/android.jar" ]; then jar="$sdk/platforms/android-35/android.jar"; break; fi
done
if [ -z "$jar" ]; then
  echo 'android.jar (API 35) not found: the start of a game in Java was NOT tested.' >&2
  if [ "${1:-}" = --if-available ]; then exit 77; fi
  exit 0
fi
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
mkdir "$out/gen" "$out/app" "$out/android" "$out/test"
# R.java without aapt: only its names are needed to compile, no resource is read here.
python3 -I - "$out/gen/R.java" <<'PYTHON'
from pathlib import Path
import re, sys
names = {}
for java in Path('android/java/xyz').rglob('*.java'):
    for kind, name in re.findall(r'(?<![\w.])R\.(\w+)\.(\w+)', java.read_text()):
        names.setdefault(kind, set()).add(name)
body = ''.join(f'public static final class {k}{{' + ''.join(f'public static final int {n}={i};' for i, n in enumerate(sorted(v), 1)) + '}' for k, v in sorted(names.items()))
Path(sys.argv[1]).write_text('package xyz.pocketui.app;public final class R{' + body + '}\n')
PYTHON
javac --release 8 -encoding UTF-8 -nowarn -Xlint:-options -classpath "$jar" -d "$out/app" \
  android/java/xyz/pocketui/app/*.java "$out/gen/R.java" android/java/moe/shizuku/server/*.java android/java/moe/shizuku/api/*.java 2>&1 | { grep -v '^Note:' || true; } &
app=$!
# The test's Android goes before android.jar, whose classes only throw.
find scripts/android/test/jvm/android scripts/android/test/jvm/org scripts/android/test/launch -name '*.java' > "$out/sources"
javac --release 8 -encoding UTF-8 -nowarn -Xlint:-options -classpath "$jar" -d "$out/android" "@$out/sources"
wait "$app"
javac --release 8 -encoding UTF-8 -nowarn -Xlint:-options -classpath "$out/android:$out/app:$jar" -d "$out/test" scripts/android/test/LaunchAttemptsTest.java scripts/android/test/FolderPickTest.java
java -Xmx256m -Djava.io.tmpdir="$out" -cp "$out/test:$out/android:$out/app:$jar" xyz.pocketui.app.FolderPickTest
# A storage that hangs in rename(): only the app's own rename in the test process.
cc -shared -fPIC -O1 -o "$out/rename-hangs.so" scripts/android/test/rename-hangs.c -ldl
LD_PRELOAD="$out/rename-hangs.so" java -Xmx128m -Djava.io.tmpdir="$out" -cp "$out/test:$out/android:$out/app:$jar" xyz.pocketui.app.LaunchAttemptsTest
