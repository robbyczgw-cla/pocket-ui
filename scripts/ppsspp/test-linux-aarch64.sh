#!/bin/bash
# Host check on the unpacked PPSSPP 2.0.2 (facf1f40) tree with submodules, before patching.
# Overlay just the patched files so the input remains untouched.
set -euo pipefail
src=$(cd "${1:?unpacked PPSSPP source tree}" && pwd)
pdir=$(cd "$(dirname "$0")" && pwd)
patches=(
  "$pdir/no-xbrz-aarch64.patch"
  "$pdir/skip-buffer-effects-backbuffer.patch"
  "$pdir/no-case-probe-write.patch"
)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
for patch in "${patches[@]}"; do
  git apply --numstat "$patch" | while read -r added removed path; do
    mkdir -p "$(dirname "$path")"
    [ -f "$path" ] || cp "$src/$path" "$path"
  done
done
for patch in "${patches[@]}"; do
  git apply --check "$patch"
  git apply "$patch"
done
cat > check.cpp <<'CPP'
#include "libretro/libretro_core_options.h"
#include "GPU/Common/TextureScalerCommon.h"
#include <cassert>
#include <cstring>

struct LegacyFilter : TextureScalerCommon {
    using TextureScalerCommon::ScaleNearest;
};

int main() {
    bool type = false, shader = false;
    for (auto *opt = option_defs_us; opt->key; ++opt) {
        if (!strcmp(opt->key, "ppsspp_texture_scaling_type")) {
            type = true;
            assert(!strcmp(opt->default_value, "bicubic"));
            assert(!strcmp(opt->values[0].value, "bicubic") && !opt->values[1].value);
        }
        if (!strcmp(opt->key, "ppsspp_texture_shader")) {
            shader = true;
            assert(!strcmp(opt->default_value, "disabled"));
            assert(!strcmp(opt->values[0].value, "disabled"));
            assert(!strcmp(opt->values[1].value, "MMPX") && !opt->values[2].value);
        }
    }
    assert(type && shader);

    u32 src[] = {0xff101010, 0xff00ff00, 0x0080ff88, 0x12345678};
    for (int f = 2; f <= 5; ++f) {
        u32 dst[102] = {};
        LegacyFilter::ScaleNearest(f, src, dst + 1, 2, 2);
        assert(dst[0] == 0 && dst[1 + 4*f*f] == 0);
        for (int y = 0; y < 2*f; ++y)
            for (int x = 0; x < 2*f; ++x)
                assert(dst[1 + y*2*f + x] == src[2*(y >= f) + (x >= f)]);
    }
}
CPP
"${CXX:-c++}" -std=c++17 -DHAVE_NO_LANGEXTRA -I. -I"$src" -I"$src/ext" -I"$src/libretro/libretro-common/include" \
  -ffunction-sections -fdata-sections -Wl,--gc-sections GPU/Common/TextureScalerCommon.cpp check.cpp -o check
./check
echo "PPSSPP options and legacy texture scaling passed"
