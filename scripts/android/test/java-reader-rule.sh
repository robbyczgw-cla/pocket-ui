#!/bin/bash
# Real production file readers; narrow host Android API doubles; no SDK/device/network.
set -euo pipefail
cd "$(dirname "$0")/../../.."
. scripts/android/test/jvm-env.sh
reader_require_jvm "${1:-}"
reader_require_proc "${1:-}"
python3 -I scripts/android/test/test-reader-watchdog.py -q
reader_test_dir=$(mktemp -d)
trap 'rm -rf "$reader_test_dir"' EXIT
rustc --edition=2021 -C opt-level=1 scripts/android/test/file-fault-corpus.rs -o "$reader_test_dir/corpus"
# Gate PATHs need not include ripgrep. A failing process substitution also
# escapes set -e; build the checked source list with the required Python instead.
python3 -I - "$reader_test_dir/java-sources" <<'PYTHON'
from pathlib import Path
import sys
sources = sorted(str(path) for path in Path('scripts/android/test/jvm').rglob('*.java'))
if not sources:
    raise SystemExit('Missing JVM file-reader test sources')
Path(sys.argv[1]).write_text('\n'.join(sources) + '\n')
PYTHON
javac --release 8 -d "$reader_test_dir/classes" "@$reader_test_dir/java-sources" \
  android/java/xyz/pocketui/app/{GameCopy,GameDirect,SaveBackup,SaveCopy,SavesTransfer,UpdateInstaller,Views,NetworkRule}.java \
  android/java/xyz/pocketui/app/{PadChord,PadMenu,HandheldProfile,EmulatorKeys,EmulatorIntents,PressGate,FrontApp,TargetKey,LaunchNote,PressSlot,ExtrasJournal,RunningGame,RootMark,FileAccess,ContinueFeed,DisplayGuard,BackDedupe,PlayerSlot,InputRoster,StickKeys,Awake,ResumableDownload}.java \
  scripts/android/test/{GameDirectTest,GameCopySetTest,JavaReaderRule,ViewsTest,ExtrasKeysTest,EmulatorIntentsTest,ContinueFeedTest,UpdateSignerTest,DisplayGuardTest,BackDedupeTest,PlayerSlotTest,InputRosterTest,StickKeysTest,SavesTransferTest,ResumableDownloadTest}.java
java -Xmx128m -cp "$reader_test_dir/classes" xyz.pocketui.app.JavaReaderRule --seeds "$reader_test_dir/seeds"
"$reader_test_dir/corpus" "$reader_test_dir/faults" "$reader_test_dir/seeds"
java -Xmx128m -cp "$reader_test_dir/classes" xyz.pocketui.app.GameDirectTest
# A disc sheet naming a folder beside its own: one private folder holds them all (GameCopy.prepareSet).
java -Xmx128m -cp "$reader_test_dir/classes" xyz.pocketui.app.GameCopySetTest
java -Xmx128m -cp "$reader_test_dir/classes" xyz.pocketui.app.ViewsTest
# Android extras: the pad chord, the pause menu over other emulator apps and their keys (docs/ANDROID-EXTRAS.md).
java -Xmx128m -cp "$reader_test_dir/classes" xyz.pocketui.app.ExtrasKeysTest
# External emulator launch intents (EmulatorIntents.java).
java -Xmx128m -cp "$reader_test_dir/classes" xyz.pocketui.app.EmulatorIntentsTest
# The home screen's Continue: the view's list as the widget reads it, and no game from a Recents replay (docs/ANDROID-CONTINUE-WIDGET.md).
java -Xmx128m -cp "$reader_test_dir/classes" xyz.pocketui.app.ContinueFeedTest
# Updates: an APK with the app's own key goes on to Android's installer, another key is refused (docs/UPDATE-CHANNEL.md).
java -Xmx128m -cp "$reader_test_dir/classes" xyz.pocketui.app.UpdateSignerTest
# Dual-screen display guards: secondary-display launch moves once to default display, and Presentations never cover their own Activity.
java -Xmx128m -cp "$reader_test_dir/classes" xyz.pocketui.app.DisplayGuardTest
# Android 14+: a physical KEYCODE_BACK press must not double-fire through OnBackInvokedCallback.
java -Xmx128m -cp "$reader_test_dir/classes" xyz.pocketui.app.BackDedupeTest
# Android :player lifecycle: relaunching a game tears down a parked background PlayerActivity and releases its lock.
java -Xmx128m -cp "$reader_test_dir/classes" xyz.pocketui.app.PlayerSlotTest
# Android 8/9 (API 26-28): gamepad roster formatting must not call InputDevice.isExternal() below API 29.
java -Xmx128m -cp "$reader_test_dir/classes" xyz.pocketui.app.InputRosterTest
# The launcher's D-pad keys: a pad that reports its D-pad as keys and as a hat makes one step, two pads don't disturb each other.
java -Xmx128m -cp "$reader_test_dir/classes" xyz.pocketui.app.StickKeysTest
# Settings > Saves: the picked backup stays at hand until the import ended, and the finished ZIP has nothing private in it.
java -Xmx128m -cp "$reader_test_dir/classes" xyz.pocketui.app.SavesTransferTest "$reader_test_dir/saves" tests/fixtures/saves-export-plan.json
# Downloads (cheats, cores): resumed across the redirects to the release's download host, HTTPS at every stop.
java -Xmx128m -cp "$reader_test_dir/classes" xyz.pocketui.app.ResumableDownloadTest
# The lower screen companion while playing (LowerManualView): its rules, page folders and translated words.
bash scripts/android/test/lower-manual-pager.sh
# A game's start in Java: every start ends once, a hanging app list or storage never holds the UI thread or the shelf.
bash scripts/android/test/launch-attempts.sh
python3 -I scripts/android/test/run-java-reader-rule.py "$reader_test_dir/classes" "$reader_test_dir/faults"
