# CHD images for the tests

Real `chdman` output (MAME 0.264, Ubuntu's `mame-tools` package) of tiny synthetic images: a few dozen sectors of
zeros with the headers a disc's serial is read from (an ISO 9660 file system with `SYSTEM.CNF` or `UMD_DATA.BIN`, a
Saturn or Dreamcast `IP.BIN`). No game data. Made with `make-images.py <dir>`, then:

- `ps1.chd`, `sat.chd`: `chdman createcd -i ps1.cue` / `sat.cue` (default codecs: cdlz, cdzl, cdfl)
- `ps1-zstd.chd`: `chdman createcd -c cdzs,cdzl`
- `dc.chd`: `chdman createcd -i dc.gdi` (a GD-ROM: three tracks, the third the high-density area)
- `ps2.chd`, `psp.chd`: `chdman createdvd` (default codecs: lzma, zlib, huff, flac)
- `ps2-zstd.chd`: `chdman createdvd -c zstd`

Used by `src/disc_serial.rs` (`real_chdman_images_give_their_serial`).
