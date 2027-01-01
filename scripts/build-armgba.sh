#!/bin/sh
# The pinned ARM64 arqGBA (GBA, Game Boy and Game Boy Color; src/armgba.rs) through the normal core builder:
#   scripts/build-armgba.sh OUT WORK
# Needs zig 0.17.0, cmake, make, git, network. glibc 2.17 symbols (brick-build-cores.sh BRICK_TARGET_OVERRIDE, as DSperate): one
# build for every ROCKNIX package and image, the Brick's card and dArkOS. zlib 1.3.1 is linked in (pinned in brick-build-cores.sh).
# OUT gets cores/armgba_libretro.so, licences/armgba/, sources/armgba-06ce1ec.tar.gz (arqGBA v2.6.1, Arqulators and zlib) and CORES.txt, the
# input of scripts/armgba-files.sh (make-install-zip.sh, make-fat-install.sh and release-channel.sh --armgba).
set -eu
OUT=${1:?output directory}; WORK=${2:?work directory}
HERE=$(cd "$(dirname "$0")" && pwd)
# In the repository: scripts/; in a release's cores/armgba/ the builder lies beside this recipe (armgba-files.sh).
BUILDER=$HERE/brick-build-cores.sh
[ -f "$BUILDER" ] || BUILDER=$HERE/../scripts/brick-build-cores.sh
mkdir -p "$WORK/sysroot"
exec env BRICK_CORES=armgba BRICK_SYSROOT="${BRICK_SYSROOT:-$WORK/sysroot}" JOBS="${JOBS:-2}" \
    bash "$BUILDER" "$OUT" "$WORK"
