//! The page itself: one HTML file, one style sheet, scripts (vanilla JS), the two Barlow faces of the device and an
//! icon, all compiled into pocket-ui (`include_str!`/`include_bytes!`). Nothing is fetched from anywhere else, which
//! the Content-Security-Policy (`http::SECURITY_HEADERS`) enforces in the browser too.

pub const INDEX_HTML: &str = include_str!("page/index.html");
pub const APP_CSS: &str = include_str!("page/app.css");
pub const COVER_DIAGNOSTICS_JS: &str = include_str!("page/cover-diagnostics.js");
pub const ACCOUNTS_JS: &str = include_str!("page/accounts.js");
pub const APP_JS: &str = include_str!("page/app.js");
/// Saves and Pocket Sync (`saves.rs`, `pockets.rs`), loaded before app.js.
pub const SAVES_JS: &str = include_str!("page/saves.js");
pub const SAVES_CSS: &str = include_str!("page/saves.css");
pub const MEDIA_UPDATE_CSS: &str = include_str!("page/media-update.css");
pub const MEDIA_UPDATE_JS: &str = include_str!("page/media-update.js");
pub const TABLE_CSS: &str = include_str!("page/table.css");
pub const TABLE_JS: &str = include_str!("page/table.js");
pub const CUSTOMIZE_CSS: &str = include_str!("page/customize.css");
pub const CUSTOMIZE_JS: &str = include_str!("page/customize.js");
/// The Lens builder (`lens.rs`).
pub const LENS_CSS: &str = include_str!("page/lens.css");
pub const LENS_JS: &str = include_str!("page/lens.js");
pub const ICON_SVG: &str = include_str!("page/icon.svg");
pub const MANIFEST: &str = include_str!("page/manifest.webmanifest");
pub const FONT_BODY: &[u8] = include_bytes!("../../assets/fonts/Barlow-Medium.ttf");
pub const FONT_TITLE: &[u8] = include_bytes!("../../assets/fonts/BarlowCondensed-SemiBold.ttf");

pub fn index(version: &str) -> String {
    let upload_tab = if crate::device::darkos_port() {
        ""
    } else {
        r##"<a href="#/upload" data-tab="upload">Upload</a>"##
    };
    INDEX_HTML.replace("{{v}}", version).replace("{{upload_tab}}", upload_tab)
}

/// A file of the page by its path: (content type, bytes, may be kept by the browser).
pub fn find(path: &str) -> Option<(&'static str, &'static [u8], bool)> {
    Some(match path {
        "/" | "/index.html" | "/table" => ("text/html; charset=utf-8", INDEX_HTML.as_bytes(), false),
        "/app.css" => ("text/css; charset=utf-8", APP_CSS.as_bytes(), true),
        "/cover-diagnostics.js" => ("text/javascript; charset=utf-8", COVER_DIAGNOSTICS_JS.as_bytes(), true),
        "/accounts.js" => ("text/javascript; charset=utf-8", ACCOUNTS_JS.as_bytes(), true),
        "/app.js" => ("text/javascript; charset=utf-8", APP_JS.as_bytes(), true),
        "/saves.js" => ("text/javascript; charset=utf-8", SAVES_JS.as_bytes(), true),
        "/saves.css" => ("text/css; charset=utf-8", SAVES_CSS.as_bytes(), true),
        "/media-update.css" => ("text/css; charset=utf-8", MEDIA_UPDATE_CSS.as_bytes(), true),
        "/media-update.js" => ("text/javascript; charset=utf-8", MEDIA_UPDATE_JS.as_bytes(), true),
        "/table.css" => ("text/css; charset=utf-8", TABLE_CSS.as_bytes(), true),
        "/table.js" => ("text/javascript; charset=utf-8", TABLE_JS.as_bytes(), true),
        "/customize.css" => ("text/css; charset=utf-8", CUSTOMIZE_CSS.as_bytes(), true),
        "/customize.js" => ("text/javascript; charset=utf-8", CUSTOMIZE_JS.as_bytes(), true),
        "/lens.css" => ("text/css; charset=utf-8", LENS_CSS.as_bytes(), true),
        "/lens.js" => ("text/javascript; charset=utf-8", LENS_JS.as_bytes(), true),
        "/icon.svg" | "/favicon.ico" => ("image/svg+xml", ICON_SVG.as_bytes(), true),
        "/manifest.webmanifest" => ("application/manifest+json", MANIFEST.as_bytes(), true),
        "/fonts/body.ttf" => ("font/ttf", FONT_BODY, true),
        "/fonts/title.ttf" => ("font/ttf", FONT_TITLE, true),
        _ => return None,
    })
}
