//! Soft-patch matching and upload helpers for the web companion (`POST /api/patch/match`,
//! `kind=patch` on `/api/upload*`).
//!
//! For BPS and UPS patches (which embed the expected base ROM's CRC-32 and size), the server finds
//! matching games in the player's library using the identify checksum cache first and fast
//! size-filtered CRC-32 checks for uncached ROMs. IPS patches (and unmatched BPS/UPS files) let
//! the player pick a console and target game in the browser.

use std::io::{BufRead, Read};
use std::path::Path;

use serde_json::{json, Value};

use super::api::{game_id, Ctx, LibCache};
use super::http::{self, Request, Response};
use crate::{archive, rom_id, softpatch};

/// Largest raw patch body accepted directly by `POST /api/patch/match` (browser normally extracts
/// the 12-byte footer locally and sends only `crc` + `size` in the query).
const MATCH_BODY_MAX: u64 = 16 << 20;

/// One base ROM in the library whose checksum matches a patch's expected source CRC-32.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RomMatch {
    pub id: String,
    pub name: String,
    pub system: String,
    pub system_name: String,
    /// True when the raw file (or archive entry) CRC-32 matches; false when only the headerless
    /// or byte-swapped alternate CRC-32 matches.
    pub exact: bool,
}

/// Computes `(raw_crc, alt_crc)` for a single patchable ROM, reading from `cache` first and
/// skipping loose files whose size cannot possibly match `source_size` (including common copier
/// headers of 16, 64, or 512 bytes). When `source_size` is `None`, only already-cached entries are
/// checked so an unsized lookup never reads every ROM on the SD card.
fn rom_crcs(cache: &mut rom_id::Cache, dirty: &mut bool, system: &str, rom: &Path, source_size: Option<usize>) -> Option<(u32, Option<u32>)> {
    if !softpatch::is_patchable(rom, &[]) {
        return None;
    }
    let meta = std::fs::metadata(rom).ok()?;
    let len = meta.len();
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as u64);
    if let Some(cached) = cache.sums_of(rom, (len, mtime)) {
        let sums = cached?;
        return Some((sums.crc, sums.alt));
    }
    // Without an expected source size, avoid scanning uncached ROMs on slow SD cards.
    let want = source_size?;
    let ext = rom.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    if matches!(ext.as_str(), "zip" | "7z") {
        let (crc, size) = archive::rom_crc(rom, &[])?;
        cache.insert(system, rom, (len, mtime), Some(rom_id::Sums { crc, alt: None }));
        *dirty = true;
        if size as usize != want {
            return None;
        }
        return Some((crc, None));
    }
    if ext == "rar" {
        return None;
    }
    if len == 0 || len > rom_id::MAX_HASH {
        return None;
    }
    let want_u64 = want as u64;
    if len != want_u64 && len != want_u64 + 16 && len != want_u64 + 64 && len != want_u64 + 512 {
        return None;
    }
    if let Ok(Some(sums)) = rom_id::checksums(system, rom) {
        cache.insert(system, rom, (len, mtime), Some(sums));
        *dirty = true;
        return Some((sums.crc, sums.alt));
    }
    // Fallback for cartridge systems outside No-Intro's list: stream CRC-32 directly.
    let mut file = std::fs::File::open(rom).ok()?;
    let mut hasher = crc32fast::Hasher::new();
    let mut buf = [0u8; 32 * 1024];
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let crc = hasher.finalize();
    cache.insert(system, rom, (len, mtime), Some(rom_id::Sums { crc, alt: None }));
    *dirty = true;
    Some((crc, None))
}

/// Finds every patchable ROM in `lib` matching `source_crc` (optionally filtered by `source_size`),
/// returning exact matches first and then alphabetical by game name.
pub fn match_crc(data_dir: &Path, lib: &LibCache, source_crc: u32, source_size: Option<usize>) -> Vec<RomMatch> {
    let mut cache = rom_id::Cache::load(data_dir);
    let mut dirty = false;
    let mut matches = Vec::new();
    for sys in &lib.systems {
        for game in &sys.games {
            let own_sys = sys.own_id(&game.path);
            let Some((crc, alt)) = rom_crcs(&mut cache, &mut dirty, own_sys, &game.path, source_size) else {
                continue;
            };
            let exact = if crc == source_crc {
                true
            } else if alt == Some(source_crc) {
                false
            } else {
                continue;
            };
            matches.push(RomMatch {
                id: game_id(&game.path),
                name: game.name.clone(),
                system: sys.name.clone(),
                system_name: sys.fullname.clone(),
                exact,
            });
        }
    }
    if dirty {
        let _ = cache.save(data_dir);
    }
    matches.sort_by(|a, b| b.exact.cmp(&a.exact).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    matches
}

/// Detects patch format from filename or leading magic bytes.
fn detect_format(name: Option<&str>, bytes: &[u8]) -> Option<softpatch::Format> {
    if let Some(n) = name.and_then(|n| softpatch::Format::of(Path::new(n))) {
        return Some(n);
    }
    if bytes.starts_with(b"BPS1") {
        Some(softpatch::Format::Bps)
    } else if bytes.starts_with(b"UPS1") {
        Some(softpatch::Format::Ups)
    } else if bytes.starts_with(b"PATCH") {
        Some(softpatch::Format::Ips)
    } else {
        None
    }
}

/// `POST /api/patch/match`: identifies matching base ROMs for a patch.
///
/// Accepts either:
/// - Query parameters `?crc=<8hex>[&size=<bytes>][&format=bps|ups]` (zero-upload browser check), or
/// - A raw patch file in the request body (`?name=<file.bps>`), inspected with [`softpatch::inspect`].
pub fn match_request(ctx: &Ctx, req: &Request, body: &mut impl BufRead) -> Response {
    let lib = ctx.library();
    if let Some(crc_hex) = req.query("crc").filter(|s| !s.is_empty()) {
        let Ok(crc) = u32::from_str_radix(crc_hex.trim(), 16) else {
            return Response::error(400, "Invalid checksum.");
        };
        let size = req.query("size").and_then(|s| s.parse::<usize>().ok());
        let format = req.query("format").unwrap_or("bps");
        let found = match_crc(&ctx.shared.data_dir, &lib, crc, size);
        return answer(format, Some(crc), size, found);
    }
    let bytes = match http::read_body(body, req, MATCH_BODY_MAX) {
        Ok(b) => b,
        Err(status) => {
            return Response::error(status, if status == 413 { "That patch is too large to inspect at once." } else { "The request was cut off." });
        }
    };
    let Some(format) = detect_format(req.query("name"), &bytes) else {
        return Response::error(400, "Only .ips, .bps and .ups patch files are supported.");
    };
    let meta = match softpatch::inspect(format, &bytes) {
        Ok(m) => m,
        Err(softpatch::Error::TooBig) => return Response::error(400, "This patch makes the game too big for pocket-core."),
        Err(_) => return Response::error(400, "This file is damaged or not a valid patch."),
    };
    let found = match meta.source_crc {
        Some(crc) => match_crc(&ctx.shared.data_dir, &lib, crc, meta.source_size),
        None => Vec::new(),
    };
    answer(format.ext(), meta.source_crc, meta.source_size, found)
}

fn answer(format: &str, source_crc: Option<u32>, source_size: Option<usize>, found: Vec<RomMatch>) -> Response {
    let list: Vec<Value> = found
        .into_iter()
        .map(|m| {
            json!({
                "id": m.id,
                "name": m.name,
                "system": m.system,
                "systemName": m.system_name,
                "exact": m.exact,
            })
        })
        .collect();
    Response::json(
        200,
        &json!({
            "ok": true,
            "format": format,
            "sourceCrc": source_crc.map(|c| format!("{c:08x}")),
            "sourceSize": source_size,
            "matches": list,
        }),
    )
}

/// Systems in the library that hold at least one patchable game (for the manual console/game picker).
pub fn patchable_systems(lib: &LibCache) -> Vec<Value> {
    lib.systems
        .iter()
        .filter_map(|sys| {
            let count = sys.games.iter().filter(|g| softpatch::is_patchable(&g.path, &[])).count();
            (count > 0).then(|| json!({ "id": sys.name, "name": sys.fullname, "games": count }))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    #[test]
    fn match_crc_uses_cache_only_without_size_and_persists_new_sums() {
        let d = TestDir::new("patch-match-cache");
        let data = d.join("data");
        let gba = d.join("roms/gba");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&gba).unwrap();
        let rom = gba.join("Metroid.gba");
        let bytes = b"METROID_GBA_BYTES_1234";
        std::fs::write(&rom, bytes).unwrap();
        let crc = crc32fast::hash(bytes);

        let sys = crate::library::System {
            name: "gba".into(),
            fullname: "Game Boy Advance".into(),
            emulator: None,
            core: None,
            emulators: Vec::new(),
            games: vec![crate::library::Game { name: "Metroid".into(), path: rom.clone() }],
            parts: Vec::new(),
        };
        let lib = LibCache::build(vec![sys], Vec::new());

        // Without source_size, uncached ROMs are not hashed from disk.
        assert!(match_crc(&data, &lib, crc, None).is_empty(), "unsized lookup skips uncached ROMs");
        // With source_size, the ROM is matched and its checksum is persisted to rom_id::Cache.
        let found = match_crc(&data, &lib, crc, Some(bytes.len()));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Metroid");
        // Now cached (using nanosecond mtime), even an unsized lookup hits the cache immediately.
        let cached_found = match_crc(&data, &lib, crc, None);
        assert_eq!(cached_found.len(), 1, "nanosecond cache stamp hits on subsequent unsized lookup");
    }
}
