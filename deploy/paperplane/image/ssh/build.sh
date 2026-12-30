#!/bin/sh
# The guarded SSH server of the PaperPlaneOS image, and its helper.
#   build.sh OUT [TARGET]    TARGET is a zig target: aarch64-linux-musl (the image), x86_64-linux-musl (test-session.py)
# Result in OUT: dropbear (dropbear, dropbearkey and scp in one program), ssh-session, wrapper (this folder's dropbear,
# /usr/sbin/dropbear in the image), LICENSE, and SHA256SUMS over the four. Static, stripped; the same bytes every time.
# The source is the one the system is built from, at its pinned checksum: SSH_SOURCE=<tarball> uses a local copy.
# Needs zig 0.13 (ZIG=<program>), make, patch, tar with bzip2, sha256sum, and curl without a local copy.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
name=dropbear_2025.89.orig.tar.bz2
url=https://snapshot.debian.org/archive/debian/20261101T000000Z/pool/main/d/dropbear/$name
sha=0d1f7ca711cfc336dc8a85e672cab9cfd8223a02fe2da0a4a7aeb58c9e113634
die() { echo "build.sh: $*" >&2; exit 1; }

out=${1:?usage: build.sh OUT [TARGET]}
target=${2:-aarch64-linux-musl}
case $target in
    aarch64-linux-musl) cpu=-mcpu=cortex_a53 ;;
    x86_64-linux-musl) cpu=-mcpu=x86_64 ;;
    *) die "unknown target $target" ;;
esac
zig=${ZIG:-zig}
command -v "$zig" >/dev/null || die "no zig"
case $("$zig" version) in 0.13.*) ;; *) die "needs zig 0.13, this is $("$zig" version)" ;; esac
mkdir -p "$out"
out=$(cd "$out" && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/pp-ssh-build.XXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' INT TERM

source=${SSH_SOURCE:-}
if [ -z "$source" ]; then
    source=$work/$name
    curl -fsSL --retry 3 -o "$source" "$url" || die "cannot download $url"
fi
[ "$(sha256sum <"$source" | cut -d' ' -f1)" = "$sha" ] || die "$source is not the pinned source"

# One fixed path inside, whatever TMPDIR is: some messages name their source file.
mkdir "$work/src"
tar -xjf "$source" -C "$work/src" --strip-components=1
cd "$work/src"
patch -p1 -s <"$here/session.patch"
cp "$here/localoptions.h" localoptions.h
cp "$here/session.c" src/ssh-gate.c
flags="-Os $cpu -ffunction-sections -fdata-sections -ffile-prefix-map=$work/src=."
cc="$zig cc -target $target"
{
    ./configure --host="${target%%-*}-linux-musl" CC="$cc" AR="$zig ar" RANLIB="$zig ranlib" CFLAGS="$flags" \
        LDFLAGS="-s -Wl,--gc-sections -Wl,--build-id=none" --enable-static --enable-bundled-libtom --disable-zlib \
        --disable-lastlog --disable-utmp --disable-utmpx --disable-wtmp --disable-wtmpx --disable-pututline \
        --disable-pututxline --disable-harden &&
    make -j4 PROGRAMS="dropbear dropbearkey scp" MULTI=1 STATIC=1 &&
    $cc $flags -s -static -Wall -Wextra -Werror -Wl,--gc-sections -Wl,--build-id=none -DSSH_SESSION_TOOL \
        -o ssh-session "$here/session.c"
} >"$work/log" 2>&1 || { tail -n 30 "$work/log" >&2; die "the build failed"; }
rm -f "$out/SHA256SUMS"
install -m 755 dropbearmulti "$out/dropbear"
install -m 755 ssh-session "$out/ssh-session"
install -m 755 "$here/dropbear" "$out/wrapper"
install -m 644 LICENSE "$out/LICENSE"
cd "$out"
sha256sum dropbear ssh-session wrapper LICENSE >SHA256SUMS
cat SHA256SUMS
