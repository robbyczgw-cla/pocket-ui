//! Hardened Web Companion endpoints for custom themes (`themes/<slug>/theme.json`, `wood.png`, `wallpaper.png`)
//! and community PNG bezels (`frames/<pack>/<system>.png` + `<system>.info`).
//!
//! Every route sits behind `api::respond`'s Host, Same-Origin, pairing/tailnet, CSRF, and game-running barriers.
//! File operations never join untrusted paths: slugs and console IDs pass strict ASCII whitelists, directories are
//! opened exclusively via `DirFd` (`O_NOFOLLOW`), uploads enforce byte/pixel/decoder-memory/free-space caps and
//! re-encode PNGs cleanly, writes use `O_CREAT | O_EXCL | O_NOFOLLOW` temp files + `sync_all` + atomic `renameat`,
//! and UI reloads hand off atomically to the App thread via `Edit::ThemeChanged` / `Edit::FramesChanged`.

use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Mutex;

use serde_json::{json, Value};

use super::api::{self, Ctx};
use super::files;
use super::http::{self, Request, Response};
use super::Edit;
use crate::bezel;
use crate::custom_theme;
use crate::fsutil::dirfd::{self, DirFd};

/// Maximum custom bezel entries stored across `<data>/frames/`.
pub const MAX_CUSTOM_FRAMES: usize = 64;

/// Serializes community bezel mutations (upload/delete) so concurrent requests targeting the same
/// `(pack, system)` cannot interleave PNG and `.info` writes or race `MAX_CUSTOM_FRAMES`.
static FRAME_LOCK: Mutex<()> = Mutex::new(());

/// Measures free space via `measure_free` and reserves room for `bytes` plus `files::RESERVE` (256 MiB)
/// under the same reservation lock so concurrent uploads finishing mid-check cannot drop out of accounting.
pub fn reserve_space_measured<F>(measure_free: F, bytes: u64, max: u64) -> Result<files::Reservation, Response>
where
    F: FnOnce() -> Option<u64>,
{
    files::reserve_measured(measure_free, bytes, max).map_err(|e| match e {
        files::Refused::TooBig(m) => Response::error(413, &m),
        files::Refused::NoSpace(m) => Response::error(507, &m),
        other => Response::error(other.status(), "Could not reserve space for upload."),
    })
}

/// Reserves room for `bytes` plus `files::RESERVE` (256 MiB) given `free` bytes (or `None` when
/// `fstatvfs` failed). Rejects unknown free space and accounts for parallel uploads holding a
/// [`files::Reservation`].
pub fn reserve_space_with_free(free: Option<u64>, bytes: u64, max: u64) -> Result<files::Reservation, Response> {
    reserve_space_measured(|| free, bytes, max)
}

/// Checks and reserves space on `dir` via `fstatvfs` + the shared concurrent-upload reservation under the
/// same lock. Fails closed (HTTP 507) if `fstatvfs` fails or concurrent uploads would consume the 256 MiB reserve.
fn reserve_space(dir: &DirFd, bytes: u64, max: u64) -> Result<files::Reservation, Response> {
    reserve_space_measured(|| dir.fs_space().ok().map(|s| s.free_bytes), bytes, max)
}

/// Ensures `<data>/<root_name>` exists without following symlinks at `<root_name>` or below.
fn open_data_subdir(data_dir: &Path, root_name: &str) -> Result<(DirFd, Vec<DirFd>), Response> {
    let base = DirFd::open_root_allow_mount(data_dir)
        .map_err(|_| Response::error(500, "Could not open storage folder."))?;
    base.ensure_rel_dir(Path::new(root_name))
        .map_err(|e| {
            if e.raw_os_error() == Some(libc::ELOOP) || e.kind() == std::io::ErrorKind::NotADirectory {
                Response::error(403, "Refused: target folder is a symbolic link.")
            } else {
                Response::error(500, "Could not open target folder.")
            }
        })
}

/// Checks that `name` inside `dir` is either absent or a regular file (never a symlink/directory).
fn ensure_regular_or_absent(dir: &DirFd, name: &str) -> Result<Option<libc::stat>, Response> {
    match dir.stat_entry(OsStr::new(name)) {
        Ok(st) => {
            if (st.st_mode as libc::mode_t & libc::S_IFMT) != libc::S_IFREG {
                return Err(Response::error(403, "Refused: destination is not a regular file."));
            }
            Ok(Some(st))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(Response::error(500, "Could not inspect destination file.")),
    }
}

/// Stages `bytes` into an exclusive `O_NOFOLLOW` temp file inside `dir` and calls `sync_all`.
fn stage_file_in_dir(dir: &DirFd, prefix: &str, bytes: &[u8]) -> Result<String, Response> {
    let (tmp_name, mut file, _) = dir
        .create_temp_file(prefix, 0o644)
        .map_err(|_| Response::error(500, "Could not stage upload file."))?;
    let write_ok = (|| -> std::io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    if write_ok.is_err() {
        let _ = dir.unlink_file(OsStr::new(&tmp_name));
        return Err(Response::error(500, "Could not save uploaded file."));
    }
    Ok(tmp_name)
}

/// Writes `bytes` atomically to `name` inside `dir` via an exclusive `O_NOFOLLOW` temp file + `sync_all` + `renameat`.
/// Refuses to overwrite a symlink target and removes the temp file on any error.
fn write_atomic_in_dir(dir: &DirFd, created: &[DirFd], name: &str, bytes: &[u8]) -> Result<(), Response> {
    let _ = ensure_regular_or_absent(dir, name)?;
    let tmp_name = stage_file_in_dir(dir, ".upload", bytes)?;
    let publish_ok = (|| -> std::io::Result<()> {
        dir.rename_replace_within(OsStr::new(&tmp_name), OsStr::new(name))?;
        dirfd::sync_dirs_checked(dir, created)?;
        Ok(())
    })();
    if publish_ok.is_err() {
        let _ = dir.unlink_file(OsStr::new(&tmp_name));
        return Err(Response::error(500, "Could not save uploaded file."));
    }
    Ok(())
}

/// Stages a bezel PNG + `.info` pair in `pack_dir`, backs up any existing PNG for rollback, gates
/// publication on `approve` (e.g. App `Edit::FramesChanged`), and publishes both files together.
/// If `approve` rejects or either rename fails, the previous PNG + `.info` pair is preserved intact
/// (or rolled back cleanly) and all staged temp files are removed.
pub fn commit_bezel_pair<A, R>(
    pack_dir: &DirFd,
    created: &[DirFd],
    png_name: &str,
    png_bytes: &[u8],
    info_name: &str,
    info_bytes: &[u8],
    approve: A,
    mut rename_fn: R,
) -> Result<(), Response>
where
    A: FnOnce() -> Result<(), Response>,
    R: FnMut(&DirFd, &OsStr, &OsStr) -> std::io::Result<()>,
{
    let existing_png = ensure_regular_or_absent(pack_dir, png_name)?;
    let _ = ensure_regular_or_absent(pack_dir, info_name)?;

    // Back up any existing PNG before touching either live file so a mid-pair failure rolls back cleanly.
    // Leave any existing hashless legacy `.info` untouched before the PNG swap: `bezel::info_frame_resolved`
    // derives the cutout directly from the in-RAM PNG bytes when `.info` omits `png_sha256`, whereas binding
    // an unverified legacy `.info` to the prior PNG hash would turn stale coordinates into a hash-verified match
    // if the PNG swap fails or rolls back.
    let rollback_tmp = if let Some(st) = existing_png {
        let cap = (st.st_size.max(0) as u64)
            .max(bezel::MAX_CUSTOM_BEZEL_BYTES)
            .min(64 << 20);
        let old_bytes = pack_dir
            .read_file_bounded(OsStr::new(png_name), cap)
            .map_err(|_| Response::error(500, "Could not read existing bezel for safe replacement."))?;
        Some(stage_file_in_dir(pack_dir, ".rollback", &old_bytes)?)
    } else {
        None
    };

    let cleanup_staged = |temps: &[Option<&str>]| {
        for t in temps.iter().flatten() {
            let _ = pack_dir.unlink_file(OsStr::new(t));
        }
    };

    let png_tmp = match stage_file_in_dir(pack_dir, ".upload", png_bytes) {
        Ok(name) => name,
        Err(resp) => {
            cleanup_staged(&[rollback_tmp.as_deref()]);
            return Err(resp);
        }
    };
    let info_tmp = match stage_file_in_dir(pack_dir, ".upload", info_bytes) {
        Ok(name) => name,
        Err(resp) => {
            cleanup_staged(&[Some(png_tmp.as_str()), rollback_tmp.as_deref()]);
            return Err(resp);
        }
    };

    // Wait for App approval (e.g. no game starting) before touching either live file.
    if let Err(resp) = approve() {
        cleanup_staged(&[
            Some(png_tmp.as_str()),
            Some(info_tmp.as_str()),
            rollback_tmp.as_deref(),
        ]);
        return Err(resp);
    }

    // Hold the bezel pair write lock around both renames (and any rollback) so in-process readers
    // (`bezel::info_frame`) never observe a half-swapped PNG + `.info` pair.
    let _pair_guard = bezel::pair_write_lock();

    // Publish PNG first; if this fails, both live files are still untouched.
    if rename_fn(pack_dir, OsStr::new(&png_tmp), OsStr::new(png_name)).is_err() {
        cleanup_staged(&[Some(png_tmp.as_str()), Some(info_tmp.as_str()), rollback_tmp.as_deref()]);
        return Err(Response::error(500, "Could not publish bezel image."));
    }

    // Publish `.info`; if this fails, immediately roll back the PNG so image and hole coordinates never diverge.
    if rename_fn(pack_dir, OsStr::new(&info_tmp), OsStr::new(info_name)).is_err() {
        let _ = pack_dir.unlink_file(OsStr::new(&info_tmp));
        if let Some(ref rb) = rollback_tmp {
            let restored = rename_fn(pack_dir, OsStr::new(rb), OsStr::new(png_name)).is_ok();
            let _ = dirfd::sync_dirs_checked(pack_dir, created);
            if restored {
                return Err(Response::error(500, "Could not publish bezel metadata; previous bezel preserved."));
            }
            // Never delete the rollback backup if restore failed: it is the only intact copy of the prior PNG.
            return Err(Response::error(
                500,
                "Could not publish bezel metadata and could not restore previous bezel image; backup kept.",
            ));
        }
        let cleaned = pack_dir.unlink_file(OsStr::new(png_name)).is_ok();
        let _ = dirfd::sync_dirs_checked(pack_dir, created);
        if cleaned {
            return Err(Response::error(500, "Could not publish bezel metadata; upload aborted."));
        }
        return Err(Response::error(
            500,
            "Could not publish bezel metadata and could not remove partial bezel image.",
        ));
    }

    if let Some(ref rb) = rollback_tmp {
        let _ = pack_dir.unlink_file(OsStr::new(rb));
    }
    if dirfd::sync_dirs_checked(pack_dir, created).is_err() {
        return Err(Response::error(500, "Could not sync bezel folder."));
    }
    Ok(())
}

fn ensure_ready(ctx: &Ctx) -> Result<(), Response> {
    if ctx.shared.playing() {
        return Err(Response::json(503, &json!({ "error": "A game is running. Try again after quitting.", "playing": true })));
    }
    if ctx.stopped.load(Ordering::Relaxed) {
        return Err(Response::error(503, "The web companion is off."));
    }
    Ok(())
}

// ---- Themes endpoints -------------------------------------------------------------------------------------------

/// `GET /api/themes`
pub fn list_themes(ctx: &Ctx) -> Response {
    let dirs = custom_theme::current_dirs(&ctx.shared.data_dir);
    let themes = custom_theme::list_summaries(&dirs);
    let active_slug = crate::palette::custom_theme_slug();
    let list: Vec<Value> = themes
        .iter()
        .map(|t| {
            json!({
                "slug": t.slug,
                "name": t.name,
                "author": t.author,
                "base": t.base,
                "active": active_slug.as_deref() == Some(t.slug.as_str()),
                "hasWood": t.has_wood,
                "hasWallpaper": t.has_wallpaper,
                "preview": {
                    "void": custom_theme::format_hex(t.preview_void),
                    "label": custom_theme::format_hex(t.preview_label),
                    "amber": custom_theme::format_hex(t.preview_amber),
                    "chalk": custom_theme::format_hex(t.preview_chalk),
                }
            })
        })
        .collect();
    Response::json(
        200,
        &json!({
            "themes": list,
            "activeCustom": active_slug,
            "activeLabel": crate::palette::active_theme_label(),
            "maxThemes": custom_theme::MAX_THEMES,
        }),
    )
}

/// `POST /api/themes/upload?slug=<slug>&kind=<json|wood|wallpaper>&activate=<0|1>`
pub fn upload_theme(ctx: &Ctx, req: &Request, body: &mut impl Read) -> Result<Response, Response> {
    let slug = req
        .query("slug")
        .map(|s| s.trim().to_string())
        .filter(|s| custom_theme::valid_slug(s))
        .ok_or_else(|| Response::error(400, "Choose a theme slug using lowercase letters, numbers, hyphens or underscores."))?;
    let kind = req.query("kind").unwrap_or("json");
    let activate = req.query("activate").is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));

    match kind {
        "json" => {
            let bytes = http::read_body(body, req, custom_theme::MAX_JSON_BYTES).map_err(|status| {
                Response::error(status, if status == 413 { "Theme JSON exceeds the 64 KB limit." } else { "The upload was cut off." })
            })?;
            let parsed = custom_theme::parse_theme_json(&slug, &bytes)
                .map_err(|msg| Response::error(400, &msg))?;
            ensure_ready(ctx)?;

            let (themes_dir, mut created) = open_data_subdir(&ctx.shared.data_dir, custom_theme::DIR)?;
            // Enforce MAX_THEMES when adding a new slug.
            let existing = themes_dir.stat_entry(OsStr::new(&slug)).is_ok()
                || themes_dir.stat_entry(OsStr::new(&format!("{slug}.json"))).is_ok();
            if !existing {
                let count = custom_theme::list_summaries(&[ctx.shared.data_dir.join(custom_theme::DIR)]).len();
                if count >= custom_theme::MAX_THEMES {
                    return Err(Response::error(400, "Theme limit reached. Delete an unused custom theme first."));
                }
            }
            let _space = reserve_space(&themes_dir, bytes.len() as u64, custom_theme::MAX_JSON_BYTES)?;
            let (slug_dir, sub_created) = themes_dir
                .ensure_rel_dir(Path::new(&slug))
                .map_err(|e| {
                    if e.raw_os_error() == Some(libc::ELOOP) || e.kind() == std::io::ErrorKind::NotADirectory {
                        Response::error(403, "Refused: theme folder is a symbolic link.")
                    } else {
                        Response::error(500, "Could not create theme folder.")
                    }
                })?;
            created.extend(sub_created);
            write_atomic_in_dir(&slug_dir, &created, "theme.json", &bytes)?;

            ctx.shared
                .edit(Edit::ThemeChanged { slug: Some(slug.clone()), activate })
                .map_err(|msg| Response::error(409, &msg))?;
            Ok(Response::json(
                200,
                &json!({
                    "ok": true,
                    "slug": parsed.slug,
                    "name": parsed.name,
                    "adjustments": parsed.adjustments,
                }),
            ))
        }
        "wood" | "wallpaper" => {
            let is_wood = kind == "wood";
            let cap = if is_wood { custom_theme::MAX_WOOD_BYTES } else { custom_theme::MAX_WALLPAPER_BYTES };
            let bytes = http::read_body(body, req, cap).map_err(|status| {
                let msg = if status == 413 {
                    if is_wood { "Wood texture PNG exceeds 1 MB." } else { "Wallpaper PNG exceeds 4 MB." }
                } else {
                    "The upload was cut off."
                };
                Response::error(status, msg)
            })?;
            let (pic, clean_png) = if is_wood {
                custom_theme::validate_wood_png(&bytes)
            } else {
                custom_theme::validate_wallpaper_png(&bytes)
            }
            .map_err(|msg| Response::error(400, &msg))?;
            ensure_ready(ctx)?;

            let (themes_dir, mut created) = open_data_subdir(&ctx.shared.data_dir, custom_theme::DIR)?;
            let slug_dir = themes_dir
                .open_subdir(OsStr::new(&slug))
                .map_err(|e| {
                    if e.raw_os_error() == Some(libc::ELOOP) || e.kind() == std::io::ErrorKind::NotADirectory {
                        Response::error(403, "Refused: theme folder is a symbolic link.")
                    } else {
                        Response::error(404, "Upload theme.json for this theme first.")
                    }
                })?;
            let _space = reserve_space(&slug_dir, clean_png.len() as u64, cap)?;
            let file_name = if is_wood { "wood.png" } else { "wallpaper.png" };
            write_atomic_in_dir(&slug_dir, &mut created, file_name, &clean_png)?;

            ctx.shared
                .edit(Edit::ThemeChanged { slug: Some(slug.clone()), activate: false })
                .map_err(|msg| Response::error(409, &msg))?;
            Ok(Response::json(
                200,
                &json!({
                    "ok": true,
                    "slug": slug,
                    "kind": kind,
                    "width": pic.w,
                    "height": pic.h,
                }),
            ))
        }
        _ => Err(Response::error(400, "Unknown theme asset kind.")),
    }
}

/// `POST /api/themes/delete` with JSON body `{ "slug": "<slug>" }`
pub fn delete_theme(ctx: &Ctx, req: &Request, body: &mut impl Read) -> Result<Response, Response> {
    let v = api::json_body(req, body)?;
    let slug = v
        .get("slug")
        .and_then(|s| s.as_str())
        .map(str::trim)
        .filter(|s| custom_theme::valid_slug(s))
        .ok_or_else(|| Response::error(400, "Invalid theme slug."))?;
    ensure_ready(ctx)?;

    let (themes_dir, _) = open_data_subdir(&ctx.shared.data_dir, custom_theme::DIR)?;
    let mut removed = false;

    // Folder theme `<slug>/`
    if let Ok(st) = themes_dir.stat_entry(OsStr::new(slug)) {
        let ftype = st.st_mode as libc::mode_t & libc::S_IFMT;
        if ftype == libc::S_IFLNK {
            return Err(Response::error(403, "Refused: target is a symbolic link."));
        }
        if ftype == libc::S_IFDIR {
            let sub = themes_dir
                .open_subdir(OsStr::new(slug))
                .map_err(|_| Response::error(403, "Refused: theme folder cannot be opened safely."))?;
            for name in ["theme.json", "wood.png", "wallpaper.png"] {
                if let Ok(fst) = sub.stat_entry(OsStr::new(name)) {
                    if (fst.st_mode as libc::mode_t & libc::S_IFMT) == libc::S_IFREG {
                        let _ = sub.unlink_file(OsStr::new(name));
                    }
                }
            }
            drop(sub);
            let _ = themes_dir.unlink_dir(OsStr::new(slug));
            removed = true;
        }
    }
    // Flat file `<slug>.json`
    let flat = format!("{slug}.json");
    if let Ok(st) = themes_dir.stat_entry(OsStr::new(&flat)) {
        let ftype = st.st_mode as libc::mode_t & libc::S_IFMT;
        if ftype == libc::S_IFLNK {
            return Err(Response::error(403, "Refused: target is a symbolic link."));
        }
        if ftype == libc::S_IFREG {
            let _ = themes_dir.unlink_file(OsStr::new(&flat));
            removed = true;
        }
    }

    if !removed {
        return Err(Response::error(404, "That custom theme was not found."));
    }
    ctx.shared
        .edit(Edit::ThemeChanged { slug: None, activate: false })
        .map_err(|msg| Response::error(409, &msg))?;
    Ok(Response::json(200, &json!({ "ok": true, "slug": slug })))
}

// ---- Community Bezel endpoints ----------------------------------------------------------------------------------

/// Lists uploaded bezel PNGs inside `<data>/frames/` safely without following symlinks.
fn scan_custom_frames(data_dir: &Path) -> Vec<Value> {
    let frames_path = data_dir.join("frames");
    let Ok(frames_dir) = DirFd::open_root_no_follow(&frames_path) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(&frames_path) else {
        return Vec::new();
    };
    let mut packs: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| custom_theme::valid_slug(n))
        .collect();
    packs.sort();

    let mut out = Vec::new();
    for pack in packs {
        let Ok(pack_fd) = frames_dir.open_subdir(OsStr::new(&pack)) else { continue };
        let Ok(files) = std::fs::read_dir(frames_path.join(&pack)) else { continue };
        let mut names: Vec<String> = files
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        names.sort();
        for fname in names {
            let Some(stem) = fname.strip_suffix(".png") else { continue };
            if !bezel::valid_system_id(stem) {
                continue;
            }
            let Ok(st) = pack_fd.stat_entry(OsStr::new(&fname)) else { continue };
            if (st.st_mode as libc::mode_t & libc::S_IFMT) != libc::S_IFREG {
                continue;
            }
            let png_path = frames_path.join(&pack).join(&fname);
            let resolved = bezel::info_frame_resolved(&frames_path.join(&pack), stem, (640, 480));
            let (w, h) = resolved
                .as_ref()
                .and_then(|f| f.dimensions())
                .or_else(|| crate::image::png_size(&png_path))
                .unwrap_or((0, 0));
            let hole = resolved.map(|f| [f.hole.x, f.hole.y, f.hole.w, f.hole.h]);
            out.push(json!({
                "pack": pack,
                "system": stem,
                "systemName": crate::system_names::short(stem).unwrap_or(stem),
                "file": fname,
                "width": w,
                "height": h,
                "bytes": st.st_size.max(0) as u64,
                "hole": hole,
            }));
        }
    }
    out
}

/// Popular console IDs offered in the Web Companion bezel upload picker.
const BEZEL_SYSTEM_CHOICES: &[&str] = &[
    "gb", "gbc", "gba", "nes", "snes", "n64", "nds", "psx", "psp",
    "mastersystem", "megadrive", "gamegear", "segacd", "sega32x", "saturn", "dreamcast",
    "pcengine", "ngp", "ngpc", "wonderswan", "wonderswancolor", "atarilynx", "arcade", "neogeo", "pico-8",
];

/// `GET /api/frames`
pub fn list_frames(ctx: &Ctx) -> Response {
    let frames = scan_custom_frames(&ctx.shared.data_dir);
    let systems: Vec<Value> = BEZEL_SYSTEM_CHOICES
        .iter()
        .map(|&id| json!({ "id": id, "name": crate::system_names::long(id).unwrap_or(id) }))
        .collect();
    Response::json(
        200,
        &json!({
            "frames": frames,
            "systems": systems,
            "maxFrames": MAX_CUSTOM_FRAMES,
        }),
    )
}

/// `POST /api/frames/upload?system=<sys>&pack=<pack>`
pub fn upload_frame(ctx: &Ctx, req: &Request, body: &mut impl Read) -> Result<Response, Response> {
    let system = req
        .query("system")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| bezel::valid_system_id(s))
        .ok_or_else(|| Response::error(400, "Choose a supported console for this bezel."))?;
    let pack = req
        .query("pack")
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_else(|| "custom".into());
    if !custom_theme::valid_slug(&pack) {
        return Err(Response::error(400, "Bezel pack name must use lowercase letters, numbers, hyphens or underscores."));
    }

    let bytes = http::read_body(body, req, bezel::MAX_CUSTOM_BEZEL_BYTES).map_err(|status| {
        Response::error(status, if status == 413 { "Bezel PNG exceeds the 8 MB limit." } else { "The upload was cut off." })
    })?;
    let validated = bezel::validate_and_decode_bezel_png(&bytes)
        .map_err(|msg| Response::error(400, &msg))?;
    let info_bytes = bezel::info_json_for_bezel(validated.w, validated.h, validated.hole, &validated.png);
    ensure_ready(ctx)?;

    let _guard = FRAME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (frames_dir, mut created) = open_data_subdir(&ctx.shared.data_dir, "frames")?;
    let (pack_dir, sub_created) = frames_dir.ensure_rel_dir(Path::new(&pack)).map_err(|e| {
        if e.raw_os_error() == Some(libc::ELOOP) || e.kind() == std::io::ErrorKind::NotADirectory {
            Response::error(403, "Refused: bezel folder is a symbolic link.")
        } else {
            Response::error(500, "Could not create bezel pack folder.")
        }
    })?;
    created.extend(sub_created);

    let png_name = format!("{system}.png");
    let info_name = format!("{system}.info");
    let existing_png = ensure_regular_or_absent(&pack_dir, &png_name)?;
    let _ = ensure_regular_or_absent(&pack_dir, &info_name)?;
    let replacing = existing_png.is_some();
    if !replacing && scan_custom_frames(&ctx.shared.data_dir).len() >= MAX_CUSTOM_FRAMES {
        return Err(Response::error(400, "Bezel limit reached. Delete an unused bezel first."));
    }

    let rollback_bytes = existing_png.map_or(0, |st| st.st_size.max(0) as u64);
    let total_bytes = (validated.png.len() as u64)
        .saturating_add(info_bytes.len() as u64)
        .saturating_add(rollback_bytes);
    let max_bytes = bezel::MAX_CUSTOM_BEZEL_BYTES
        .saturating_mul(2)
        .saturating_add(64 << 10);
    let _space = reserve_space(&pack_dir, total_bytes, max_bytes)?;

    commit_bezel_pair(
        &pack_dir,
        &created,
        &png_name,
        &validated.png,
        &info_name,
        &info_bytes,
        || {
            ctx.shared
                .edit(Edit::FramesChanged)
                .map_err(|msg| Response::error(409, &msg))
        },
        |d, from, to| d.rename_replace_within(from, to),
    )?;

    Ok(Response::json(
        200,
        &json!({
            "ok": true,
            "pack": pack,
            "system": system,
            "width": validated.w,
            "height": validated.h,
            "hole": [validated.hole.x, validated.hole.y, validated.hole.w, validated.hole.h],
        }),
    ))
}

/// `POST /api/frames/delete` with JSON body `{ "pack": "<pack>", "system": "<sys>" }`
pub fn delete_frame(ctx: &Ctx, req: &Request, body: &mut impl Read) -> Result<Response, Response> {
    let v = api::json_body(req, body)?;
    let pack = v
        .get("pack")
        .and_then(|s| s.as_str())
        .map(str::trim)
        .filter(|s| custom_theme::valid_slug(s))
        .ok_or_else(|| Response::error(400, "Invalid bezel pack name."))?;
    let system = v
        .get("system")
        .and_then(|s| s.as_str())
        .map(str::trim)
        .filter(|s| bezel::valid_system_id(s))
        .ok_or_else(|| Response::error(400, "Invalid console ID."))?;
    ensure_ready(ctx)?;

    let _guard = FRAME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (frames_dir, _) = open_data_subdir(&ctx.shared.data_dir, "frames")?;
    let pack_dir = frames_dir.open_subdir(OsStr::new(pack)).map_err(|e| {
        if e.raw_os_error() == Some(libc::ELOOP) || e.kind() == std::io::ErrorKind::NotADirectory {
            Response::error(403, "Refused: bezel folder is a symbolic link.")
        } else {
            Response::error(404, "That bezel was not found.")
        }
    })?;

    let mut removed = false;
    for name in [format!("{system}.png"), format!("{system}.info")] {
        if let Ok(st) = pack_dir.stat_entry(OsStr::new(&name)) {
            let ftype = st.st_mode as libc::mode_t & libc::S_IFMT;
            if ftype == libc::S_IFLNK {
                return Err(Response::error(403, "Refused: target is a symbolic link."));
            }
            if ftype == libc::S_IFREG {
                let _ = pack_dir.unlink_file(OsStr::new(&name));
                removed = true;
            }
        }
    }
    drop(pack_dir);
    // Clean up pack folder if now empty.
    let _ = frames_dir.unlink_dir(OsStr::new(pack));

    if !removed {
        return Err(Response::error(404, "That bezel was not found."));
    }
    ctx.shared
        .edit(Edit::FramesChanged)
        .map_err(|msg| Response::error(409, &msg))?;
    Ok(Response::json(200, &json!({ "ok": true, "pack": pack, "system": system })))
}
