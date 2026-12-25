//! The web companion's "Themes & bezels" page (`tests/web_customize_page.js` drives `src/web/page/app.js` and
//! `customize.js`): every theme shows its own three colours under the page's `style-src 'self'`, and the page's helpers
//! refuse the attributes that policy drops. Needs Node; where there is none the test says so and passes.

use std::process::Command;

#[test]
fn every_theme_shows_its_colours_under_the_pages_policy() {
    let root = &std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let page = format!("{root}/src/web/page");
    let out = match Command::new("node").arg(format!("{root}/tests/web_customize_page.js")).arg(format!("{page}/app.js")).arg(format!("{page}/customize.js")).output() {
        Ok(out) => out,
        Err(e) => {
            eprintln!("SKIPPED: no node ({e})");
            return;
        }
    };
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
}
