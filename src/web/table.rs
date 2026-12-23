//! Web companion endpoints for the live game table (`/table`, `/api/table*`).
//!
//! Designed to stay lightweight and safe while a game is running:
//! - Resolves the active game from `Shared::now_playing` (or the latest entry in `recents.json`, or `?id=`).
//! - Never leaks local filesystem paths in JSON responses.
//! - Saves personal notes and bookmarks atomically to `<data>/game-table/<system>/<stem>-<hash>.json`.
//! - Streams `.txt` and `.md` guide uploads directly to disk in 64 KB chunks; PDF guide uploads and
//!   uncached PDF extractions are refused while a game is running so 1 GB handhelds never OOM. A game that starts
//!   while a PDF is still streaming, being parsed or cut into pages stops that work with `503 {"playing": true}`.
//! - Note and bookmark saves share the handheld's per-game serialized update (`game_table::update_state`).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use serde_json::json;

use super::api::{game_id, json_body, stripe, Ctx};
use super::files;
use super::http::{Request, Response};
use crate::game_table::{self, GuideKind, ManualSource, UploadError};
use crate::screenscraper::manual::Kept;

/// Maximum single JPEG page served by `/api/table/manual`.
const MANUAL_PAGE_MAX: u64 = 16 << 20;
/// Minimum free disk space required on the card before accepting a guide upload (64 MB).
const GUIDE_MIN_FREE: u64 = 64 << 20;

struct Target {
    id: String,
    system: String,
    name: String,
    path: PathBuf,
    playing: bool,
}

fn lang() -> String {
    format!("{:?}", crate::i18n::current()).to_lowercase()
}

fn system_fullname(ctx: &Ctx, system: &str) -> String {
    let cached = ctx.cached_library();
    cached
        .as_ref()
        .and_then(|c| c.systems.iter().find(|s| crate::region_pairs::same_shelf(&s.name, system)).map(|s| s.fullname.clone()))
        .unwrap_or_else(|| system.to_string())
}

/// Resolves the game for a table request: explicit `?id=` (checked against now playing, recents, or library),
/// else currently running game (`Shared::now_playing`), else most recently played game (`recents.json`).
fn resolve_target(ctx: &Ctx, req: &Request, body_id: Option<&str>) -> Option<Target> {
    let wanted_id = req.query("id").or(body_id).filter(|s| !s.is_empty());
    let now = ctx.shared.now_playing.lock().unwrap().clone();

    if let Some(id) = wanted_id {
        if let Some(n) = now.as_ref().filter(|n| game_id(&n.path) == id) {
            return Some(Target {
                id: game_id(&n.path),
                system: n.system.clone(),
                name: n.name.clone(),
                path: n.path.clone(),
                playing: ctx.shared.playing(),
            });
        }
        let recents = crate::recents::Recents::load(&ctx.shared.data_dir);
        if let Some(r) = recents.list.into_iter().find(|r| game_id(&r.path) == id) {
            return Some(Target {
                id: game_id(&r.path),
                system: r.system,
                name: r.name,
                path: r.path,
                playing: false,
            });
        }
        if !ctx.shared.playing() {
            let lib = ctx.library();
            if let Some((s, g)) = lib.game(id) {
                let sys = &lib.systems[s];
                let gm = &sys.games[g];
                return Some(Target {
                    id: game_id(&gm.path),
                    system: sys.name.clone(),
                    name: gm.name.clone(),
                    path: gm.path.clone(),
                    playing: false,
                });
            }
        }
        return None;
    }

    if let Some(n) = now {
        return Some(Target {
            id: game_id(&n.path),
            system: n.system,
            name: n.name,
            path: n.path,
            playing: ctx.shared.playing(),
        });
    }

    let recents = crate::recents::Recents::load(&ctx.shared.data_dir);
    let r = recents.list.into_iter().next()?;
    Some(Target {
        id: game_id(&r.path),
        system: r.system,
        name: r.name,
        path: r.path,
        playing: false,
    })
}

/// Resolves manual pages safely: while a game runs, only already-cached pages are returned
/// so uncached PDFs are never read or extracted during gameplay. A game that starts while an
/// uncached PDF is being read or cut into pages stops that work: `Err(GameStarted)`.
fn resolve_manual_for_web(ctx: &Ctx, t: &Target, src: &ManualSource) -> Result<Option<Vec<Kept>>, game_table::GameStarted> {
    if ctx.shared.playing() {
        Ok(game_table::resolve_cached_manual_pages(&ctx.shared.data_dir, &t.system, &t.path, src))
    } else {
        let busy = game_started_since(ctx);
        game_table::resolve_local_manual_pages_unless(&ctx.shared.data_dir, &t.system, &t.path, src, &busy)
    }
}

/// True once a game runs or has started since this call (even one already over again): heavy PDF work must stop.
fn game_started_since(ctx: &Ctx) -> impl Fn() -> bool + '_ {
    let games = ctx.shared.games_started.load(Ordering::Relaxed);
    move || ctx.shared.playing() || ctx.shared.games_started.load(Ordering::Relaxed) != games
}

/// `503` with `playing: true`: heavy PDF work waits until the game is closed.
fn playing_refusal(message: &str) -> Response {
    Response::json(503, &json!({ "error": message, "playing": true })).with("Retry-After", "10")
}

/// `GET /api/table[?id=...]`: current (or latest) game's note, manual page count, bookmarks, and text guides.
pub fn show(ctx: &Ctx, req: &Request) -> Response {
    let Some(t) = resolve_target(ctx, req, None) else {
        return Response::json(200, &json!({ "playing": ctx.shared.playing(), "game": null }));
    };
    let bundle = game_table::discover(&ctx.shared.data_dir, &t.system, &t.path, &lang(), false);
    let resolved = bundle.manual.as_ref().map(|src| resolve_manual_for_web(ctx, &t, src));
    // A game that started while the manual was being prepared counts as playing for this answer.
    let started = matches!(resolved, Some(Err(_)));
    let manual_pages = resolved.and_then(Result::ok).flatten();
    let manual = manual_pages.as_ref().map(|pages| {
        json!({
            "pages": pages.len(),
            "page": bundle.state.manual_page.min(pages.len().saturating_sub(1)),
        })
    });
    let guides: Vec<_> = bundle
        .text_guides
        .iter()
        .map(|g| json!({ "name": g.name, "kind": g.kind.ext(), "tooLarge": g.too_large }))
        .collect();
    Response::json(
        200,
        &json!({
            "playing": t.playing || started,
            "game": {
                "id": t.id,
                "name": t.name,
                "system": t.system,
                "systemName": system_fullname(ctx, &t.system),
                "stripe": stripe(&t.system),
            },
            "note": bundle.state.note,
            "noteMax": game_table::NOTE_MAX,
            "manual": manual,
            "guides": guides,
            "guideLine": bundle.state.guide_line,
            "activeGuide": bundle.state.active_guide,
        }),
    )
}

/// `GET /api/table/manual?page=<0-based>[&id=...]`: serves one scanned manual page as JPEG.
pub fn manual_page(ctx: &Ctx, req: &Request) -> Result<Response, Response> {
    let none = || Response::error(404, "No manual page.");
    let t = resolve_target(ctx, req, None).ok_or_else(none)?;
    let page_idx: usize = req.query("page").and_then(|p| p.parse().ok()).unwrap_or(0);
    let bundle = game_table::discover(&ctx.shared.data_dir, &t.system, &t.path, &lang(), false);
    let src = bundle.manual.as_ref().ok_or_else(none)?;
    let pages = resolve_manual_for_web(ctx, &t, src)
        .map_err(|_| playing_refusal("A game is running. The manual opens here after quitting the game."))?
        .ok_or_else(none)?;
    let Some(Kept::Jpeg(path, ..)) = pages.get(page_idx) else {
        return Err(none());
    };
    let ok_size = std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= MANUAL_PAGE_MAX);
    let mut bytes = Vec::new();
    if !ok_size || std::fs::File::open(path).and_then(|f| f.take(MANUAL_PAGE_MAX).read_to_end(&mut bytes)).is_err() {
        return Err(none());
    }
    if !bytes.starts_with(b"\xff\xd8") {
        return Err(none());
    }
    Ok(Response::new(200, "image/jpeg", bytes).with("Cache-Control", "private, max-age=3600"))
}

/// `GET /api/table/guide?name=<file>[&id=...]`: serves a discovered `.txt` or `.md` guide as UTF-8 text.
pub fn guide_text(ctx: &Ctx, req: &Request) -> Result<Response, Response> {
    let none = || Response::error(404, "No guide.");
    let t = resolve_target(ctx, req, None).ok_or_else(none)?;
    let bundle = game_table::discover(&ctx.shared.data_dir, &t.system, &t.path, &lang(), false);
    let file = match req.query("name").filter(|n| !n.is_empty()) {
        Some(name) => bundle.text_guides.iter().find(|g| g.name == name),
        None => bundle.text_guides.first(),
    }
    .ok_or_else(none)?;
    if file.too_large {
        return Err(Response::error(413, "This guide is too large for the Pocket (max 1 MB)."));
    }
    let text = game_table::read_guide_text(&file.path).map_err(|_| none())?;
    Ok(Response::new(200, "text/plain; charset=utf-8", text.into_bytes()).with("Cache-Control", "private, no-store"))
}

/// `POST /api/table/note`: updates the game's table note and/or reading bookmarks atomically.
pub fn save_note(ctx: &Ctx, req: &Request, body: &mut impl Read) -> Result<Response, Response> {
    let v = json_body(req, body)?;
    let body_id = v.get("id").and_then(|s| s.as_str());
    let t = resolve_target(ctx, req, body_id).ok_or_else(|| Response::error(404, "No active or recent game."))?;
    // Same serialized read-modify-write as the handheld reader, so a bookmark saved there at the same
    // moment can never bring back an older note (and the other way round).
    let update = game_table::SessionUpdate {
        note: v.get("note").and_then(|s| s.as_str()).map(str::to_string),
        manual_page: v.get("manualPage").and_then(|n| n.as_u64()).and_then(|n| usize::try_from(n).ok()),
        guide_line: v.get("guideLine").and_then(|n| n.as_u64()).and_then(|n| usize::try_from(n).ok()),
        active_guide: v.get("activeGuide").and_then(|s| s.as_str()).map(|g| (!g.is_empty()).then(|| g.to_string())),
        active_tab: None,
        ..game_table::SessionUpdate::default()
    };
    let state = game_table::apply_session_update(&ctx.shared.data_dir, &t.system, &t.path, &update)
        .map_err(|_| Response::error(500, "Could not save your note on the Pocket."))?;
    Ok(Response::json(
        200,
        &json!({
            "ok": true,
            "note": state.note,
            "manualPage": state.manual_page,
            "guideLine": state.guide_line,
        }),
    ))
}

/// `POST /api/table/upload?name=<filename>[&id=...][&overwrite=1]`: streams a `.txt`, `.md`, or `.pdf` guide for the active game.
pub fn upload_guide(ctx: &Ctx, req: &Request, body: &mut impl Read) -> Result<Response, Response> {
    let t = resolve_target(ctx, req, None).ok_or_else(|| Response::error(404, "No active or recent game."))?;
    let name = req.query("name").filter(|n| !n.is_empty()).ok_or_else(|| Response::error(400, "Missing file name."))?;
    let kind = GuideKind::from_path(Path::new(name))
        .filter(|k| k.is_uploadable())
        .ok_or_else(|| Response::error(400, "Only .txt, .md and .pdf guides are supported."))?;

    // PDF uploads require parsing and JPEG page extraction; refuse them while a game runs to protect 1 GB handhelds.
    if kind == GuideKind::Pdf && ctx.shared.playing() {
        return Err(playing_refusal("A game is running. Upload PDF manuals after quitting the game."));
    }

    let max_bytes = if kind.is_text() { game_table::MAX_GUIDE_TEXT_BYTES } else { game_table::MAX_GUIDE_PDF_BYTES };
    if let Some(len) = req.content_length {
        if len > max_bytes {
            return Err(Response::error(413, "That guide is too large."));
        }
    }

    let gdir = game_table::guides_dir(&ctx.shared.data_dir, &t.system);
    let _ = std::fs::create_dir_all(&gdir);
    let need = req.content_length.unwrap_or(max_bytes);
    if let Some(free) = files::free_space(&gdir) {
        if free < need.saturating_add(GUIDE_MIN_FREE) {
            return Err(Response::error(507, "Not enough free space on the Pocket."));
        }
    }

    let overwrite = req.query("overwrite") == Some("1");
    let abort = || ctx.stopped.load(Ordering::Relaxed);
    // Checked again between chunks and before parsing and placing a PDF: a game started mid-upload wins.
    let busy = game_started_since(ctx);
    let saved = game_table::stream_uploaded_guide(
        &ctx.shared.data_dir,
        &t.system,
        &t.path,
        name,
        body,
        req.content_length,
        overwrite,
        &abort,
        &busy,
    )
    .map_err(|e| match e {
        UploadError::Exists { name, message } => Response::json(409, &json!({ "error": message, "exists": true, "name": name })),
        UploadError::Playing(message) => playing_refusal(&message),
        other => Response::error(other.status(), other.message()),
    })?;
    Ok(Response::json(200, &json!({ "ok": true, "name": saved.name, "kind": saved.kind.ext() })))
}

#[cfg(test)]
mod tests {
    use std::io::BufReader;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use std::sync::atomic::Ordering;
    use std::time::Instant;

    use super::*;
    use crate::web::api::{respond, Conn, Tailnet};
    use crate::web::files::Roots;
    use crate::web::http::{self, Body};
    use crate::web::net::{SelfNode, Whois};
    use crate::web::{NowPlaying, Prefs, Shared};

    struct FakeTailnet;
    impl Tailnet for FakeTailnet {
        fn self_node(&self) -> Option<SelfNode> {
            Some(SelfNode {
                user_id: 1,
                login: "player@example.com".into(),
                tagged: false,
                hostname: "pocket".into(),
                dns_name: "pocket.tail1234.ts.net".into(),
                #[cfg(feature = "brick")]
                addrs: vec![IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1))],
            })
        }
        fn whois(&self, _: SocketAddr) -> Option<Whois> {
            Some(Whois { user_id: 1, login: "player@example.com".into(), device: "phone".into(), node: "n1".into(), tagged: false })
        }
    }

    fn body_bytes(resp: &Response) -> Vec<u8> {
        match &resp.body {
            Body::Bytes(b) => b.clone(),
            Body::Static(s) => s.to_vec(),
            Body::Stream(_) => Vec::new(),
        }
    }

    fn req(method: &str, target: &str, csrf: Option<&str>, body: &[u8]) -> (Request, Vec<u8>) {
        let mut raw = format!("{method} {target} HTTP/1.1\r\nHost: pocket\r\nSec-Fetch-Site: same-origin\r\nOrigin: http://pocket\r\n");
        if let Some(c) = csrf {
            raw.push_str(&format!("X-CSRF-Token: {c}\r\n"));
        }
        if !body.is_empty() {
            raw.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        raw.push_str("\r\n");
        let parsed = http::read_head(&mut BufReader::new(raw.as_bytes())).unwrap();
        (parsed, body.to_vec())
    }

    fn minimal_jpeg_pdf() -> Vec<u8> {
        let px = vec![180u8, 60, 40, 180, 60, 40, 180, 60, 40, 180, 60, 40];
        let mut jpg = Vec::new();
        jpeg_encoder::Encoder::new(&mut jpg, 85).encode(&px, 2, 2, jpeg_encoder::ColorType::Rgb).unwrap();
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.4\n");
        let mut offs = Vec::new();
        let mut push_obj = |id: usize, body: &[u8]| {
            offs.push(pdf.len());
            pdf.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
            pdf.extend_from_slice(body);
            pdf.extend_from_slice(b"\nendobj\n");
        };
        push_obj(1, b"<< /Type /Catalog /Pages 2 0 R >>");
        push_obj(2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
        push_obj(3, b"<< /Type /Page /Parent 2 0 R /Resources << /XObject << /Im0 4 0 R >> >> /MediaBox [0 0 2 2] /Contents 5 0 R >>");
        let mut img_obj = format!("<< /Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n", jpg.len()).into_bytes();
        img_obj.extend_from_slice(&jpg);
        img_obj.extend_from_slice(b"\nendstream");
        push_obj(4, &img_obj);
        push_obj(5, b"<< /Length 14 >>\nstream\nq 2 0 0 2 0 0 cm /Im0 Do Q\nendstream");
        let xref = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offs.len() + 1).as_bytes());
        for off in offs {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
        pdf
    }

    #[test]
    fn table_endpoints_work_live_while_a_game_runs_without_leaking_paths() {
        let dir = crate::testutil::TestDir::new("web-table-live");
        let rom_dir = dir.join("roms/snes");
        std::fs::create_dir_all(&rom_dir).unwrap();
        let rom = rom_dir.join("EarthBound (USA).sfc");
        std::fs::write(&rom, b"rom").unwrap();

        let shared = Shared::new(dir.to_path_buf(), dir.join("es_systems.cfg"), Prefs { enabled: true, trust_tailnet: true });
        *shared.listening.lock().unwrap() = vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)), 80)];
        shared.game_running.store(true, Ordering::Relaxed);
        *shared.now_playing.lock().unwrap() = Some(NowPlaying { system: "snes".into(), name: "EarthBound".into(), path: rom.clone(), since: 1_700_000_000 });

        let ctx = Ctx::new(shared.clone(), Roots::default(), Box::new(FakeTailnet));
        let conn = Conn { peer: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 2)), 44444), local: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)), 80), accepted: Instant::now(), lan: false };

        // 1. GET /table serves the companion HTML page even while a game runs.
        let (r, b) = req("GET", "/table", None, b"");
        let resp = respond(&ctx, &conn, &r, &mut BufReader::new(b.as_slice()));
        assert_eq!(resp.status, 200);
        assert!(resp.content_type.starts_with("text/html"));

        // 2. Get CSRF token from /api/session.
        let (r, b) = req("GET", "/api/session", None, b"");
        let sess: serde_json::Value = serde_json::from_slice(&body_bytes(&respond(&ctx, &conn, &r, &mut BufReader::new(b.as_slice())))).unwrap();
        let csrf = sess["csrf"].as_str().unwrap().to_string();

        // 3. POST /api/table/note saves atomically while the game is running.
        let payload = br#"{"note":"Talk to Buzz Buzz first","manualPage":4}"#;
        let (r, b) = req("POST", "/api/table/note", Some(&csrf), payload);
        let resp = respond(&ctx, &conn, &r, &mut BufReader::new(b.as_slice()));
        assert_eq!(resp.status, 200);

        // 4. POST /api/table/upload uploads a .txt guide for the running game; duplicate without overwrite returns 409.
        let (r, b) = req("POST", "/api/table/upload?name=walkthrough.txt", Some(&csrf), b"Onett: visit the meteorite.\n");
        let resp = respond(&ctx, &conn, &r, &mut BufReader::new(b.as_slice()));
        assert_eq!(resp.status, 200);

        let (r, b) = req("POST", "/api/table/upload?name=other.txt", Some(&csrf), b"Second guide\n");
        let resp = respond(&ctx, &conn, &r, &mut BufReader::new(b.as_slice()));
        assert_eq!(resp.status, 409);

        // 5. GET /api/table returns the running game, note, and uploaded guide without leaking local paths.
        let (r, b) = req("GET", "/api/table", None, b"");
        let resp = respond(&ctx, &conn, &r, &mut BufReader::new(b.as_slice()));
        assert_eq!(resp.status, 200);
        let raw_json = String::from_utf8(body_bytes(&resp)).unwrap();
        assert!(!raw_json.contains(&dir.to_string_lossy().to_string()), "must never leak local data path: {raw_json}");
        let v: serde_json::Value = serde_json::from_str(&raw_json).unwrap();
        assert_eq!(v["playing"], true);
        assert_eq!(v["game"]["name"], "EarthBound");
        assert_eq!(v["note"], "Talk to Buzz Buzz first");
        assert_eq!(v["guides"][0]["name"], "EarthBound (USA).txt");

        // 6. GET /api/table/guide returns the uploaded guide text.
        let (r, b) = req("GET", "/api/table/guide?name=EarthBound%20(USA).txt", None, b"");
        let resp = respond(&ctx, &conn, &r, &mut BufReader::new(b.as_slice()));
        assert_eq!(resp.status, 200);
        assert_eq!(String::from_utf8(body_bytes(&resp)).unwrap(), "Onett: visit the meteorite.\n");

        // 7. Verify state landed on disk in <data>/game-table/<system>/<stem>-<hash>.json.
        let state = game_table::load_state(&dir, "snes", &rom);
        assert_eq!(state.note, "Talk to Buzz Buzz first");
        assert_eq!(state.manual_page, 4);
    }

    #[test]
    fn pdf_upload_and_uncached_pdf_extraction_are_blocked_while_a_game_runs() {
        let dir = crate::testutil::TestDir::new("web-table-pdf-guard");
        let rom_dir = dir.join("roms/snes");
        std::fs::create_dir_all(&rom_dir).unwrap();
        let rom = rom_dir.join("Super Metroid.sfc");
        std::fs::write(&rom, b"rom").unwrap();
        let pdf = minimal_jpeg_pdf();

        let shared = Shared::new(dir.to_path_buf(), dir.join("es_systems.cfg"), Prefs { enabled: true, trust_tailnet: true });
        *shared.listening.lock().unwrap() = vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)), 80)];
        shared.game_running.store(true, Ordering::Relaxed);
        *shared.now_playing.lock().unwrap() = Some(NowPlaying { system: "snes".into(), name: "Super Metroid".into(), path: rom.clone(), since: 1_700_000_000 });

        let ctx = Ctx::new(shared.clone(), Roots::default(), Box::new(FakeTailnet));
        let conn = Conn { peer: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 2)), 44444), local: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)), 80), accepted: Instant::now(), lan: false };

        let (r, b) = req("GET", "/api/session", None, b"");
        let sess: serde_json::Value = serde_json::from_slice(&body_bytes(&respond(&ctx, &conn, &r, &mut BufReader::new(b.as_slice())))).unwrap();
        let csrf = sess["csrf"].as_str().unwrap().to_string();

        // 1. PDF upload is rejected with 503 while a game is running.
        let (r, b) = req("POST", "/api/table/upload?name=manual.pdf", Some(&csrf), &pdf);
        let resp = respond(&ctx, &conn, &r, &mut BufReader::new(b.as_slice()));
        assert_eq!(resp.status, 503, "PDF upload must be refused while a game runs");

        // 2. An uncached local PDF on disk must NOT be extracted by GET /api/table or /api/table/manual while playing.
        let gdir = game_table::guides_dir(&dir, "snes");
        std::fs::create_dir_all(&gdir).unwrap();
        std::fs::write(gdir.join("Super Metroid.pdf"), &pdf).unwrap();

        let (r, b) = req("GET", "/api/table", None, b"");
        let resp = respond(&ctx, &conn, &r, &mut BufReader::new(b.as_slice()));
        assert_eq!(resp.status, 200);
        let v: serde_json::Value = serde_json::from_slice(&body_bytes(&resp)).unwrap();
        assert!(v["manual"].is_null(), "uncached PDF must not be extracted during gameplay");
        assert!(!gdir.join(".pdf-cache").exists(), ".pdf-cache must not be written during gameplay");

        let (r, b) = req("GET", "/api/table/manual?page=0", None, b"");
        let resp = respond(&ctx, &conn, &r, &mut BufReader::new(b.as_slice()));
        assert_eq!(resp.status, 404);
        assert!(!gdir.join(".pdf-cache").exists());

        // 3. Once the game ends, PDF upload (with overwrite=1) succeeds and populates the cache in one read.
        shared.game_running.store(false, Ordering::Relaxed);
        let (r, b) = req("POST", "/api/table/upload?name=manual.pdf&overwrite=1", Some(&csrf), &pdf);
        let resp = respond(&ctx, &conn, &r, &mut BufReader::new(b.as_slice()));
        assert_eq!(resp.status, 200);

        // 4. Now that the PDF is cached, serving its pages while playing works without extracting anything.
        shared.game_running.store(true, Ordering::Relaxed);
        let (r, b) = req("GET", "/api/table", None, b"");
        let v: serde_json::Value = serde_json::from_slice(&body_bytes(&respond(&ctx, &conn, &r, &mut BufReader::new(b.as_slice())))).unwrap();
        assert_eq!(v["manual"]["pages"], 1);
        let (r, b) = req("GET", "/api/table/manual?page=0", None, b"");
        let resp = respond(&ctx, &conn, &r, &mut BufReader::new(b.as_slice()));
        assert_eq!(resp.status, 200);
        assert_eq!(resp.content_type, "image/jpeg");
    }

    /// Request body that runs `on_first_read` once, right after the first bytes went to the server.
    struct StartsAGame<'a, F: FnMut()> {
        inner: BufReader<&'a [u8]>,
        on_first_read: Option<F>,
    }
    impl<F: FnMut()> std::io::Read for StartsAGame<'_, F> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.inner.read(buf)?;
            if let Some(mut f) = self.on_first_read.take() {
                f();
            }
            Ok(n)
        }
    }
    impl<F: FnMut()> std::io::BufRead for StartsAGame<'_, F> {
        fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
            if let Some(mut f) = self.on_first_read.take() {
                // Hand out the bytes first, start the game right after.
                let _ = self.inner.fill_buf()?;
                f();
            }
            self.inner.fill_buf()
        }
        fn consume(&mut self, n: usize) {
            self.inner.consume(n);
        }
    }

    #[test]
    fn a_game_starting_mid_pdf_upload_stops_it_and_keeps_the_old_guide() {
        let dir = crate::testutil::TestDir::new("web-table-pdf-midway");
        let rom_dir = dir.join("roms/snes");
        std::fs::create_dir_all(&rom_dir).unwrap();
        let rom = rom_dir.join("Super Metroid.sfc");
        std::fs::write(&rom, b"rom").unwrap();
        let shared = Shared::new(dir.to_path_buf(), dir.join("es_systems.cfg"), Prefs { enabled: true, trust_tailnet: true });
        *shared.listening.lock().unwrap() = vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)), 80)];
        *shared.now_playing.lock().unwrap() = Some(NowPlaying { system: "snes".into(), name: "Super Metroid".into(), path: rom.clone(), since: 1_700_000_000 });
        let ctx = Ctx::new(shared.clone(), Roots::default(), Box::new(FakeTailnet));
        let conn = Conn { peer: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 2)), 44444), local: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)), 80), accepted: Instant::now(), lan: false };
        let (r, b) = req("GET", "/api/session", None, b"");
        let sess: serde_json::Value = serde_json::from_slice(&body_bytes(&respond(&ctx, &conn, &r, &mut BufReader::new(b.as_slice())))).unwrap();
        let csrf = sess["csrf"].as_str().unwrap().to_string();

        // The guide already there: the player's working PDF.
        let gdir = game_table::guides_dir(&dir, "snes");
        std::fs::create_dir_all(&gdir).unwrap();
        let old = minimal_jpeg_pdf();
        std::fs::write(gdir.join("Super Metroid.pdf"), &old).unwrap();
        let mut new_pdf = minimal_jpeg_pdf();
        new_pdf.extend_from_slice(b"% a newer scan\n");

        // A game that starts and keeps running, and one that starts and is over again before the upload ends.
        let starts: [(&str, Box<dyn Fn() + '_>); 2] = [
            ("still running", Box::new(|| shared.game_running.store(true, Ordering::Relaxed))),
            ("started and over", Box::new(|| {
                shared.games_started.fetch_add(1, Ordering::Relaxed);
            })),
        ];
        for (case, start) in starts {
            shared.game_running.store(false, Ordering::Relaxed);
            let (r, b) = req("POST", "/api/table/upload?name=manual.pdf&overwrite=1", Some(&csrf), &new_pdf);
            let mut body = StartsAGame { inner: BufReader::new(b.as_slice()), on_first_read: Some(|| start()) };
            let resp = respond(&ctx, &conn, &r, &mut body);
            assert_eq!(resp.status, 503, "{case}: a game that started mid-upload stops the PDF");
            let v: serde_json::Value = serde_json::from_slice(&body_bytes(&resp)).unwrap();
            assert_eq!(v["playing"], true, "{case}");
            assert_eq!(std::fs::read(gdir.join("Super Metroid.pdf")).unwrap(), old, "{case}: the working guide stays");
            assert!(!gdir.join(".pdf-cache").exists(), "{case}: no page extraction ran");
            let leftovers: Vec<_> = std::fs::read_dir(&gdir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".upload")).collect();
            assert!(leftovers.is_empty(), "{case}: temporary upload removed");
        }

        // A text guide is still welcome while the game runs.
        shared.game_running.store(true, Ordering::Relaxed);
        let (r, b) = req("POST", "/api/table/upload?name=notes.txt", Some(&csrf), b"Morph ball first.\n");
        let mut body = StartsAGame { inner: BufReader::new(b.as_slice()), on_first_read: Some(|| {}) };
        assert_eq!(respond(&ctx, &conn, &r, &mut body).status, 200);
    }
}
