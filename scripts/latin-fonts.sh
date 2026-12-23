#!/bin/sh
# Makes assets/fonts/latin/: Departure Mono, Barlow Condensed SemiBold and Barlow Medium cut down to the Latin letters
# and the marks the translations of en, de, es, fr, it and pt use, for builds with the library's `latin-fonts` feature.
# The font library keeps every glyph's outline in memory from the start: Departure Mono's 1,262
# glyphs took 4 MiB of heap with Barlow's title face, these 2.2 MiB. No glyph is changed. Needs fonttools
# (pip install fonttools). The tests of the builds that use them check that every letter of their languages is in them.
set -e
cd "$(dirname "$0")/.."
UNICODES="U+0020-007E,U+00A0-017F,U+0218-021B,U+02C6-02DD,U+2000-206F,U+20AC,U+2122,U+2190-2195,U+2212,U+2215,U+221E,U+2248,U+2260-2265,U+25A0-25CF,U+2605,U+2606,U+2713,U+FFFD"
mkdir -p assets/fonts/latin
for f in DepartureMono-Regular.otf BarlowCondensed-SemiBold.ttf Barlow-Medium.ttf; do
    pyftsubset "assets/fonts/$f" --unicodes="$UNICODES" --layout-features='*' --notdef-outline --output-file="assets/fonts/latin/$f"
done
