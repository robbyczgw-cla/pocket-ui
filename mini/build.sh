#!/bin/sh
# pocket-mini for the Miyoo Mini family: armv7 hard-float, glibc 2.28 (the stock/Allium userland), through zig, for the
# Cortex-A7 (NEON, VFPv4, hardware divide: .cargo/config.toml). Needs: rustup target add armv7-unknown-linux-gnueabihf,
# cargo-zigbuild, zig on PATH. Result: $CARGO_TARGET_DIR (or target/)/armv7-unknown-linux-gnueabihf/release/pocket-mini,
# packed by pak/make-dist.sh into Apps/pocket-ui mini.pak/bin/.
# ScreenScraper's developer id from the build machine's file, as the big pocket-ui's release builds read it
# (scripts/screenscraper-env.sh, never printed); without it the build has no ScreenScraper row and makes no request.
# The build machine's folders mapped to fixed names (scripts/release-rustflags.sh; scripts/check-binary-paths.sh checks
# the result). That sets RUSTFLAGS, and cargo then ignores .cargo/config.toml's target rustflags altogether: the
# Cortex-A7 flags go along here, or the build quietly has no NEON (every NEON path in core_video.rs and fb.rs the
# scalar one). The result is refused when its attributes do not name NEON.
set -e
cd "$(dirname "$0")"
. ../scripts/screenscraper-env.sh
REMAP_ROOT=$(cd .. && pwd -P)
. ../scripts/release-rustflags.sh
RUSTFLAGS="$RUSTFLAGS -C target-cpu=cortex-a7 -C target-feature=+neon,+vfp4"
export RUSTFLAGS
cargo zigbuild --release --target armv7-unknown-linux-gnueabihf.2.28 "$@"
bin="${CARGO_TARGET_DIR:-target}/armv7-unknown-linux-gnueabihf/release/pocket-mini"
if command -v readelf >/dev/null 2>&1 && [ -f "$bin" ]; then
  readelf -A "$bin" | grep -q 'Tag_Advanced_SIMD_arch: NEON' || { echo "$bin: built without NEON" >&2; exit 1; }
fi
