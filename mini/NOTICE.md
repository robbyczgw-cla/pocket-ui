# Notice: pocket-ui mini

`pocket-ui mini` is part of `pocket-ui`. Its own code, scripts and documentation are licensed under the
**GNU General Public License, version 2 or (at your option) any later version** (`GPL-2.0-or-later`, see
[../LICENSE](../LICENSE)).
Copyright (C) 2026 Robby Czesany (GitHub: [robbyczgw-cla](https://github.com/robbyczgw-cla)).

For the full repository inventory of shared assets, fonts, sounds, data sources and cores, see
[../NOTICE.md](../NOTICE.md). This file highlights the notices specific to `mini/`.

## Pixel Transparency (MIT)

The software **Pixel Transparency** handheld look in `mini/src/core_video.rs` is inspired by and adapted from
[PT-SkyWalker541](https://github.com/SkyWalker541/PT-SkyWalker541) by **SkyWalker541**, licensed under the
**MIT License** (compatible with GPLv2):

> MIT License
>
> Copyright (c) 2026 SkyWalker541
>
> Permission is hereby granted, free of charge, to any person obtaining a copy
> of this software and associated documentation files (the "Software"), to deal
> in the Software without restriction, including without limitation the rights
> to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
> copies of the Software, and to permit persons to whom the Software is
> furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all
> copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
> IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
> FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
> AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
> LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
> OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
> SOFTWARE.

## Fonts and themes

- **Departure Mono** (Helena Zhang, SIL Open Font License 1.1) and **Barlow** (Jeremy Tribby, SIL Open Font License 1.1):
  built into `pocket-mini` from the Latin subsets in `../assets/fonts/latin/` (`latin-fonts` feature). The nine optional
  Allium themes under `mini/pak/theme/` package Departure Mono alongside each stylesheet. Full licence texts and
  modification notices live in [../assets/fonts/OFL.txt](../assets/fonts/OFL.txt).

## Rust crates and system libraries

`mini/Cargo.toml` links permissive crates in addition to `pocket-ui`'s shared library, including `rusqlite` (MIT,
with bundled public-domain SQLite), `ureq` (MIT OR Apache-2.0), `toml` (MIT OR Apache-2.0), `png` (MIT OR Apache-2.0),
`jpeg-decoder` (MIT OR Apache-2.0), `serde` / `serde_json` (MIT OR Apache-2.0), `sha2` (MIT OR Apache-2.0),
`crc32fast` (MIT OR Apache-2.0) and `libc` (MIT OR Apache-2.0). Where a crate offers a dual licence, the
GPLv2-compatible option applies.

## No games, BIOS or cores

`mini/` contains no games, ROMs, BIOS files or third-party libretro core binaries. At run time the built-in player
loads the libretro cores already present on the player's microSD card (from Allium or OnionOS). Each core keeps its
own licence.
