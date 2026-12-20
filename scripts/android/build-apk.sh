#!/usr/bin/env bash
# Native ARM64 release APK; no Gradle, hosted CI or device required. See docs/ANDROID-MVP.md.
set -euo pipefail
cd "$(dirname "$0")/../.."
# Dedicated release identity, kept outside every checkout. Password never appears in argv or logs.
PRIVATE="${ANDROID_SIGNING_DIR:-$HOME/.local/share/pocket-ui/android-signing}"
KEY="$PRIVATE/release.jks"
PASSWORD="$PRIVATE/store-password"
# A missing key is never replaced quietly: an APK signed by another key is another app to Android (no update, saves stay
# with the old one). QA and test packages bring their own key in ANDROID_SIGNING_DIR (release.jks + store-password); a
# throwaway key for a one-off test build is made on purpose with ANDROID_ALLOW_NEW_KEY=1. First thing, so nothing is built or
# rewritten before it. ANDROID_BUILD_KEY_CHECK_ONLY=1 stops right after this check (used by the test; builds nothing).
if [ ! -f "$KEY" ] && [ "${ANDROID_ALLOW_NEW_KEY:-}" != 1 ]; then
  echo "build-apk: there is no signing key at $KEY." >&2
  echo "  A new key would make this APK another app to Android (no update over the one players have). Stopping." >&2
  echo "  - Release build: put the release key back there (or point ANDROID_SIGNING_DIR at it). Never create a new one." >&2
  echo "  - QA or test build with its own key: ANDROID_SIGNING_DIR=<folder with release.jks and store-password>." >&2
  echo "  - A throwaway test key on purpose: ANDROID_ALLOW_NEW_KEY=1 (never for a build players install)." >&2
  exit 1
fi
[ "${ANDROID_BUILD_KEY_CHECK_ONLY:-}" != 1 ] || { echo "build-apk: signing key check passed"; exit 0; }
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/27.2.12479018}"
export JAVA_HOME="${JAVA_HOME:-/opt/homebrew/opt/openjdk@17}"
export PATH="$HOME/.cargo/bin:$JAVA_HOME/bin:$PATH"
BT="$ANDROID_HOME/build-tools/${ANDROID_BUILD_TOOLS:-35.0.0}"
JAR="$ANDROID_HOME/platforms/android-35/android.jar"
OUT="$PWD/android/build"
# The APK identity follows the shared release: a new Cargo version restarts the build counter at 1 and rewrites the manifest
# (a bump can't break the build); the same version keeps its counter. versionCode is derived monotonically from version + build:
#   X.Y.Z         -> base + build                  (build 1..20; e.g. 0.11.0-android.1 = 110001, 0.11.1-android.1 = 110101)
#   X.Y.Z.W       -> base + 20 + (W-1)*3 + build   (W 1..9, build 1..3; 110021..110047, above 0.11.0 and below 0.11.1-beta.1)
#   X.Y.Z-beta.N  -> base - 49 + (N-1)*3 + build-1 (N 1..10, build 1..3; 110051..110080, strictly below rc.1 and final X.Y.Z)
#   X.Y.Z-rc.N    -> base - 19 + (N-1)*3 + build-1 (N 1..6, build 1..3; 110081..110098, strictly below final X.Y.Z)
python3 - <<'PYVERSION'
import os,re
from pathlib import Path
version=re.search(r'^version = "([^" ]+)"',Path('Cargo.toml').read_text(),re.M).group(1)
version=os.environ.get('ANDROID_VERSION') or os.environ.get('ANDROID_QA_VERSION') or version   # a public preview: ANDROID_VERSION=X.Y.Z (scripts/android/release-apk.sh)
m=re.fullmatch(r'(\d+)\.(\d+)\.(\d+)(?:\.([1-9])|-(beta|rc)\.([1-9]\d?))?',version)
assert m,'Invalid Android version: %s (expected X.Y.Z, X.Y.Z.W, X.Y.Z-beta.N or X.Y.Z-rc.N)'%version
major,minor,patch=int(m.group(1)),int(m.group(2)),int(m.group(3))
assert 0<=minor<100 and 0<=patch<100,'Android version minor/patch out of range'
hotfix,stage,pre=m.group(4),m.group(5),m.group(6)
path=Path('android/AndroidManifest.xml');text=path.read_text()
name=re.search(r'android:versionName="([^"]*)"',text).group(1)
build=int(os.environ.get('ANDROID_BUILD') or (name.rsplit('.',1)[1] if name.startswith(version+'-android.') else 1))   # ANDROID_BUILD=N: a second build of the same version
base=major*1_000_000+minor*10_000+patch*100
if hotfix is not None:
    w=int(hotfix)
    assert 0<build<=3,'APK build counter out of range for 4-part version (1..3)'
    code=base+20+(w-1)*3+build
elif stage is not None:
    n=int(pre)
    assert (stage=='beta' and 1<=n<=10) or (stage=='rc' and 1<=n<=6),'APK prerelease counter out of range'
    assert 0<build<=3,'APK build counter out of range for prerelease (1..3)'
    offset=49-(n-1)*3-(build-1) if stage=='beta' else 19-(n-1)*3-(build-1)
    assert base>offset,'APK versionCode would not be positive'
    code=base-offset
else:
    assert 0<build<=20,'APK build counter out of range (1..20; higher slots belong to hotfix and prerelease builds)'
    code=base+build
version_name='%s-android.%d'%(version,build)
if os.environ.get('ANDROID_VERSION_DRY_RUN')=='1':
    print('android manifest dry-run: %s (%d)'%(version_name,code))
else:
    new=re.sub(r'android:versionCode="\d+"','android:versionCode="%d"'%code,text,1)
    new=re.sub(r'android:versionName="[^"]*"','android:versionName="%s"'%version_name,new,1)
    if new!=text:
        path.write_text(new);print('android manifest set to %s (%d)'%(version_name,code))
PYVERSION
[ "${ANDROID_VERSION_DRY_RUN:-}" != 1 ] || exit 0
# Reject stale external caches before clearing any previous build output.
if [ -n "${ANDROID_CORE_CACHE:-}" ]; then
  python3 -I scripts/android/check-core-cache.py android/cores.lock.json "$ANDROID_CORE_CACHE/manifest.json"
fi
for tool in cargo javac keytool zip; do command -v "$tool" >/dev/null || { echo "Missing $tool" >&2; exit 1; }; done
for tool in d8 aapt zipalign apksigner; do test -x "$BT/$tool" || { echo "Missing $BT/$tool" >&2; exit 1; }; done
test -f "$JAR" && test -d "$ANDROID_NDK_HOME" || { echo 'Install Android SDK 35 and NDK 27.2.12479018' >&2; exit 1; }
# Only generated directories below this fixed output root are reset.
rm -rf "$OUT/classes" "$OUT/apk" "$OUT/dex" "$OUT/ndk-lib"
mkdir -p "$OUT/classes" "$OUT/apk/lib/arm64-v8a" "$OUT/dex" "$OUT/ndk-lib"
# An explicit prebuilt cache is read-only and checked against the complete lock by package-cores.py.
if [ -z "${ANDROID_CORE_CACHE:-}" ]; then
  ANDROID_RELEASE_SOURCES=1 scripts/android/build-cores.sh
  ANDROID_CORE_CACHE="$OUT/cores"
fi
export ANDROID_CORE_CACHE
python3 scripts/android/package-cores.py "$OUT"
# The download channel for the extra systems: android/core-channel.url (or ANDROID_CORE_CHANNEL_URL for one build). Empty = "Coming soon".
if [ -n "${ANDROID_CORE_CHANNEL_URL:-}" ]; then printf '%s\n' "$ANDROID_CORE_CHANNEL_URL" > "$OUT/apk/assets/core-channel.url"; else cp android/core-channel.url "$OUT/apk/assets/core-channel.url"; fi
python3 -I scripts/android/core_licences.py channel "$OUT/apk/assets/core-channel.url" || { echo 'build-apk: the core-channel.url is not usable' >&2; exit 1; }
mkdir -p "$OUT/apk/assets/licences"
cp "$ANDROID_CORE_CACHE"/licences/* "$OUT/apk/assets/licences/"
cp android/licences/*.txt android/licences/sources.json "$OUT/apk/assets/licences/"
cp LICENSE NOTICE.md "$OUT/apk/assets/licences/"
cp android/CORE-LICENCES.md "$OUT/apk/assets/licences/ANDROID-CORES.md"
cp android/licences/README.md "$OUT/apk/assets/licences/ANDROID-RUST-NOTICES.md"
cp assets/fonts/OFL.txt "$OUT/apk/assets/licences/FONTS-OFL.txt"
# The Chinese font files: assets/fonts, copied to files/fonts at the start (ShippedFonts.java).
sh scripts/shipped-fonts.sh "$OUT/apk/assets"
# Every core, bundled or downloadable, has its licence texts, pinned source revision, source archive and patches, or the build stops
# (as the Linux images do for their packages). The APK carries the written offer, the list the Licences page shows and the patches.
python3 -I scripts/android/core_licences.py check --cache "$ANDROID_CORE_CACHE" --downloads "$OUT/core-downloads" || { echo 'build-apk: a core lacks its licence, source or patches' >&2; exit 1; }
VERSION_NAME=$(sed -n 's/.*android:versionName="\([^"]*\)".*/\1/p' android/AndroidManifest.xml | head -1)
python3 -I scripts/android/core_licences.py offer --cache "$ANDROID_CORE_CACHE" --downloads "$OUT/core-downloads" --version "$VERSION_NAME" ${ANDROID_RELEASE_URL:+--release-url "$ANDROID_RELEASE_URL"} --out "$OUT/apk/assets/licences/SOURCE-OFFER.txt"
python3 -I scripts/android/core_licences.py list --cache "$ANDROID_CORE_CACHE" --downloads "$OUT/core-downloads" --out "$OUT/apk/assets/licences/CORES.tsv"
python3 -I scripts/android/core_licences.py patches --cache "$ANDROID_CORE_CACHE" --out "$OUT/apk/assets/licences/patches"
# The player is a separate library/process without winit: check its linked dependency graph independently.
# It stops on any linked crate that is not GPLv2-compatible, except the 7z reader's sevenz-rust2 and lzma-rust2: the same
# Apache-2.0 case as on Linux, accepted 2026-11-20 (NOTICE.md; scripts/export-public.sh lets exactly these through too).
# 24.11.2026: the 0.7 release APK stopped here once .7z play reached the player.
if ! scripts/third-party.sh --target aarch64-linux-android --manifest-path android/player/Cargo.toml --texts "$OUT/apk/assets/licences/PLAYER-RUST-LICENSES.txt" --out "$OUT/apk/assets/licences/PLAYER-RUST-CRATES.md" > "$OUT/player-licence-report.log" 2>&1; then
    other=$(grep '^  PROBLEM ' "$OUT/player-licence-report.log" | grep -v -E '^  PROBLEM  (sevenz-rust2|lzma-rust2) ' || true)
    if [ -n "$other" ] || ! grep -q '^  PROBLEM ' "$OUT/player-licence-report.log"; then
        cat "$OUT/player-licence-report.log" >&2; echo "build-apk: the player links a crate that was not accepted (above)" >&2; exit 1
    fi
    echo "player licences: only the accepted 7z crates (sevenz-rust2, lzma-rust2) are Apache-2.0-only, as on Linux (NOTICE.md)"
fi
test -s "$OUT/apk/assets/licences/PLAYER-RUST-LICENSES.txt" && test -s "$OUT/apk/assets/licences/PLAYER-RUST-CRATES.md"
# And the handheld view's library (android/handheld): the Linux app's crates, with winit (Apache-2.0); no core is linked into
# it (they load in the player's process), so it is reported, not stopped.
scripts/third-party.sh --target aarch64-linux-android --manifest-path android/handheld/Cargo.toml --texts "$OUT/apk/assets/licences/HANDHELD-RUST-LICENSES.txt" --out "$OUT/apk/assets/licences/HANDHELD-RUST-CRATES.md" > "$OUT/handheld-licence-report.log" 2>&1 || true
test -s "$OUT/apk/assets/licences/HANDHELD-RUST-LICENSES.txt" && test -s "$OUT/apk/assets/licences/HANDHELD-RUST-CRATES.md"

# Build paths out of the native libraries (the home folder of whoever builds): scripts/release-rustflags.sh, checked below.
REMAP_ROOT=$(pwd -P) . scripts/release-rustflags.sh
# ScreenScraper's developer id from this machine's file, if it has one (build.rs; never in the repository).
. scripts/screenscraper-env.sh
# 16 KB memory pages (Android 15+ devices): align our own libraries' segments like the cores' (build-cores.py). Checked by release-check.sh.
export RUSTFLAGS="$RUSTFLAGS -C link-arg=-Wl,-z,max-page-size=16384"
# Stage cargo-ndk's output outside apk/lib so stray dependency cdylibs (e.g. libsevenz_rust2-*.so) are never packaged.
cargo ndk -t arm64-v8a --platform 26 -o "$OUT/ndk-lib" build --locked --release --manifest-path android/player/Cargo.toml
cp "$OUT/ndk-lib/arm64-v8a/libpocket_core_android.so" "$OUT/apk/lib/arm64-v8a/"
# The handheld view (android/handheld): the Linux app as the second library. An example of its manifest, so it is copied by hand.
# It reports pocket-ui's own release version (the root Cargo.toml's, as the Linux binaries' POCKETUI_VERSION), not its
# manifest's: the update tour shows what is new since the version last seen (`update::app_version`;
# built as 0.2.0, an APK never showed news of 0.3 and later).
# A public preview or QA build named by ANDROID_VERSION / ANDROID_QA_VERSION is that release (as the manifest above).
APP_VERSION=${ANDROID_VERSION:-${ANDROID_QA_VERSION:-$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)}}
POCKETUI_VERSION="$APP_VERSION" cargo ndk -t arm64-v8a --platform 26 build --locked --release --manifest-path android/handheld/Cargo.toml --example pocket_handheld
cp "${CARGO_TARGET_DIR:-$PWD/android/handheld/target}/aarch64-linux-android/release/examples/libpocket_handheld.so" "$OUT/apk/lib/arm64-v8a/"
# Every packaged native library: our own and the cores.
sh scripts/check-binary-paths.sh "$OUT"/apk/lib/arm64-v8a/*.so || { echo 'build-apk: the native libraries carry build paths' >&2; exit 1; }
# The resources' ids for the Java side (R.java: the Continue widget's layouts and strings, docs/ANDROID-CONTINUE-WIDGET.md).
rm -rf "$OUT/gen" && mkdir -p "$OUT/gen"
"$BT/aapt" package -f -m -J "$OUT/gen" -M android/AndroidManifest.xml -S android/res -I "$JAR"
# With Shizuku's binder interfaces and parcel (android/java/moe, MIT; Android extras, docs/ANDROID-EXTRAS.md).
javac --release 8 -classpath "$JAR" -d "$OUT/classes" android/java/xyz/pocketui/app/*.java "$OUT/gen/xyz/pocketui/app/R.java" android/java/moe/shizuku/server/*.java android/java/moe/shizuku/api/*.java
"$BT/d8" --min-api 26 --lib "$JAR" --output "$OUT/dex" "$OUT/classes/xyz/pocketui/app/"*.class "$OUT/classes/moe/shizuku/server/"*.class "$OUT/classes/moe/shizuku/api/"*.class
"$BT/aapt" package -f -M android/AndroidManifest.xml -S android/res -I "$JAR" -F "$OUT/unsigned.apk"
cp "$OUT/dex/classes.dex" "$OUT/apk/"
(cd "$OUT/apk" && zip -qr "$OUT/unsigned.apk" .)
"$BT/zipalign" -f -P 16 4 "$OUT/unsigned.apk" "$OUT/aligned.apk"   # stored .so files on 16 KB; ours are deflated (extractNativeLibs=true), so ELF alignment is what counts
if [ ! -f "$KEY" ]; then
  (umask 077
   mkdir -p "$PRIVATE"
   test -f "$PASSWORD" || python3 -c 'import secrets; print(secrets.token_urlsafe(48))' > "$PASSWORD"
   chmod 700 "$PRIVATE"
   chmod 600 "$PASSWORD"
   keytool -genkeypair -keystore "$KEY" -storepass:file "$PASSWORD" -keypass:file "$PASSWORD" -alias pocket-ui -dname 'CN=Pocket UI Android' -keyalg RSA -keysize 3072 -validity 10000 >/dev/null 2>&1
   chmod 600 "$KEY")
fi
test -f "$PASSWORD" || { echo 'Missing signing password file' >&2; exit 1; }
"$BT/apksigner" sign --ks "$KEY" --ks-pass "file:$PASSWORD" --out "$OUT/pocket-android-mvp.apk" "$OUT/aligned.apk"
"$BT/apksigner" verify --verbose "$OUT/pocket-android-mvp.apk"
# 90 MB, a limit of our own (release-check.sh has the same): every core is in the APK since 0.5.x (PSP with its system files,
# DS, N64, Dreamcast), and the handheld view's library (the Linux app, +11 MB compressed); about 60 MB in all.
python3 - "$OUT/pocket-android-mvp.apk" <<'PY'
import hashlib,sys
from pathlib import Path
p=Path(sys.argv[1]); assert p.stat().st_size<90_000_000,'APK exceeds the 90 MB budget'; digest=hashlib.sha256(p.read_bytes()).hexdigest()
p.with_suffix('.apk.sha256').write_text(digest+'  '+p.name+'\n')
print(str(p)+'  SHA256 '+digest)
PY
