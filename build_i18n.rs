//! Packs `assets/i18n/{de,es,pt,fr,it,ko,zh,vi,ja}.tsv` (plus `brick-*.tsv` with `--features brick`) into `OUT_DIR`:
//! one deduplicated English key list (`i18n-keys.zlib`) and nine per-language value lists (`i18n-<lang>.zlib`), each
//! zlib-compressed at level 10, plus the boot screen's lines (`i18n-splash.rs`, `SPLASH_LINES`).
//!
//! Layout:
//! - `i18n-keys.zlib`: line 0 is `<exact_count>`, lines `1..=exact_count` are deduplicated exact keys (no `{`),
//!   remaining lines are deduplicated pattern keys (containing `{`).
//! - `i18n-<lang>.zlib`: lines `0..exact_count` are exact translations aligned 1:1 with exact keys (empty = absent),
//!   remaining lines are `<pattern_index>\t<translation>` rows in this language's original TSV order so pattern
//!   specificity ties break identically to raw TSV parsing.
//!
//! Used by the root `build.rs` (and thus `android/handheld/build.rs`) and by `web/build.rs`, each passing the
//! repository root path. Fresh by content (`i18n.key` hashes `build_i18n.rs`, the Brick feature flag, and every TSV),
//! so shared target folders across worktrees never keep stale tables and incremental rebuilds skip re-packing when
//! neither the packer nor any TSV changed.
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The non-English languages in `i18n::Lang::ALL` order (`Lang::De`..=`Lang::Ja`).
pub const LANGUAGES: [&str; 9] = ["de", "es", "pt", "fr", "it", "ko", "zh", "vi", "ja"];

/// The boot screen's lines (`splash::Note`, `start_stage`), in this order: `pocket-splash` takes them from a small generated
/// table (`i18n-splash.rs`, `SPLASH`) instead of linking the full packed tables. The order is `i18n::SplashLine`'s.
const SPLASH_LINES: [&str; 7] = [
    "Getting ready for the first start…",
    "Still starting…",
    "Checking the card after an unexpected power-off…",
    "Reading your games…",
    "About {n} s left",
    "About {n} min left",
    "Almost done…",
];

fn fnv(mut h: u64, bytes: &[u8]) -> u64 {
    for b in bytes {
        h = (h ^ *b as u64).wrapping_mul(0x100000001b3);
    }
    h
}

fn unescape(s: &str) -> String {
    if s.contains('\\') {
        s.replace("\\n", "\n").replace("\\t", "\t")
    } else {
        s.to_string()
    }
}

/// Parses one TSV's `English<TAB>Translation` lines the same way `src/i18n.rs`'s `Table::parse` splits them,
/// keeping `\n`/`\t` escapes intact so the packed format can delimit entries with literal `'\n'`.
/// Fails the build on missing-tab or empty-side rows so malformed entries are never silently dropped.
fn parse_tsv<'a>(file: &str, src: &'a str, out: &mut Vec<(&'a str, &'a str)>) {
    for (i, line) in src.lines().enumerate() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let (en, tr) = line
            .split_once('\t')
            .unwrap_or_else(|| panic!("i18n: {file} line {}: no tab: {line:?}", i + 1));
        let en = en.trim();
        let tr = tr.trim_start_matches('\t').trim();
        assert!(!en.is_empty() && !tr.is_empty(), "i18n: {file} line {}: empty side: {line:?}", i + 1);
        out.push((en, tr));
    }
}

/// Writes `i18n-keys.zlib`, `i18n-<lang>.zlib` for each language, and `i18n-splash.rs` into `OUT_DIR`.
pub fn pack(root: &Path) {
    let packer_path = root.join("build_i18n.rs");
    println!("cargo:rerun-if-changed={}", packer_path.display());
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let brick = std::env::var_os("CARGO_FEATURE_BRICK").is_some();

    let packer_src = std::fs::read(&packer_path).unwrap_or_else(|e| panic!("{}: {e}", packer_path.display()));
    let mut raw_files: Vec<(String, Option<String>)> = Vec::with_capacity(LANGUAGES.len());
    let mut hash = fnv(0xcbf29ce484222325, b"i18n-pack");
    hash = fnv(hash, &packer_src);
    hash = fnv(hash, &[brick as u8]);
    for lang in LANGUAGES {
        let base_path = root.join("assets/i18n").join(format!("{lang}.tsv"));
        let brick_path = root.join("assets/i18n").join(format!("brick-{lang}.tsv"));
        println!("cargo:rerun-if-changed={}", base_path.display());
        println!("cargo:rerun-if-changed={}", brick_path.display());
        let base = std::fs::read_to_string(&base_path).unwrap_or_else(|e| panic!("{}: {e}", base_path.display()));
        hash = fnv(hash, lang.as_bytes());
        hash = fnv(hash, base.as_bytes());
        let extra = if brick {
            let s = std::fs::read_to_string(&brick_path).unwrap_or_else(|e| panic!("{}: {e}", brick_path.display()));
            hash = fnv(hash, b"brick");
            hash = fnv(hash, s.as_bytes());
            Some(s)
        } else {
            None
        };
        raw_files.push((base, extra));
    }

    // The prefix is compiled into this program: a build script of another worktree (shared target folders) reads the same
    // files and makes the same hash, so only the prefix tells its outputs from these. Raise it whenever the outputs' form
    // changes (v4, 2026-12-06: `i18n-splash.rs` became the `SPLASH` table of every boot screen line).
    let key = format!("v4-{hash:016x}");
    let key_file = out.join("i18n.key");
    let expected_outputs = |dir: &Path| {
        dir.join("i18n-keys.zlib").is_file()
            && dir.join("i18n-splash.rs").is_file()
            && LANGUAGES.iter().all(|l| dir.join(format!("i18n-{l}.zlib")).is_file())
    };
    if std::fs::read_to_string(&key_file).ok().as_deref().map(str::trim) == Some(key.as_str()) && expected_outputs(&out) {
        return;
    }

    let mut exact_keys: Vec<&str> = Vec::with_capacity(6000);
    let mut exact_index: HashMap<&str, usize> = HashMap::with_capacity(6000);
    let mut pat_keys: Vec<&str> = Vec::with_capacity(1000);
    let mut pat_index: HashMap<&str, usize> = HashMap::with_capacity(1000);
    let mut per_lang: Vec<Vec<(&str, &str)>> = Vec::with_capacity(LANGUAGES.len());
    for (lang, (base, extra)) in LANGUAGES.iter().zip(&raw_files) {
        let mut entries = Vec::with_capacity(6500);
        parse_tsv(&format!("{lang}.tsv"), base, &mut entries);
        if let Some(extra) = extra {
            parse_tsv(&format!("brick-{lang}.tsv"), extra, &mut entries);
        }
        for &(en, _) in &entries {
            if en.contains('{') {
                if !pat_index.contains_key(en) {
                    let id = pat_keys.len();
                    pat_keys.push(en);
                    pat_index.insert(en, id);
                }
            } else if !exact_index.contains_key(en) {
                let id = exact_keys.len();
                exact_keys.push(en);
                exact_index.insert(en, id);
            }
        }
        per_lang.push(entries);
    }

    let mut keys_blob = String::with_capacity(280_000);
    keys_blob.push_str(&exact_keys.len().to_string());
    for k in &exact_keys {
        keys_blob.push('\n');
        keys_blob.push_str(k);
    }
    for k in &pat_keys {
        keys_blob.push('\n');
        keys_blob.push_str(k);
    }
    let keys_packed = miniz_oxide::deflate::compress_to_vec_zlib(keys_blob.as_bytes(), 10);

    // Validate and pack every language in memory before touching OUT_DIR so a failing pack never leaves mixed files.
    let mut lang_blobs: Vec<(&str, Vec<u8>)> = Vec::with_capacity(LANGUAGES.len());
    let mut splash: Vec<Vec<String>> = Vec::with_capacity(LANGUAGES.len());
    for (lang, entries) in LANGUAGES.iter().zip(&per_lang) {
        let mut dense_exact: Vec<&str> = vec![""; exact_keys.len()];
        let mut pat_rows: Vec<(usize, &str)> = Vec::new();
        let mut lines: Vec<Option<&str>> = vec![None; SPLASH_LINES.len()];
        for &(en, tr) in entries {
            if en.contains('{') {
                pat_rows.push((pat_index[en], tr));
            } else {
                let id = exact_index[en];
                assert!(dense_exact[id].is_empty(), "i18n: {lang}.tsv has duplicate exact key {en:?}");
                dense_exact[id] = tr;
            }
            if let Some(i) = SPLASH_LINES.iter().position(|l| *l == en) {
                lines[i] = Some(tr);
            }
        }
        let mut vals_blob = dense_exact.join("\n");
        for (pid, tr) in pat_rows {
            vals_blob.push('\n');
            vals_blob.push_str(&pid.to_string());
            vals_blob.push('\t');
            vals_blob.push_str(tr);
        }
        let vals_packed = miniz_oxide::deflate::compress_to_vec_zlib(vals_blob.as_bytes(), 10);
        lang_blobs.push((lang, vals_packed));
        splash.push(lines.iter().zip(SPLASH_LINES).map(|(tr, en)| unescape(tr.unwrap_or(en))).collect());
    }

    // SPLASH[line][lang]: English first, then LANGUAGES' order (`i18n::Lang::ALL`).
    let mut splash_rs = String::from("// Generated by build_i18n.rs from assets/i18n/*.tsv.\n");
    splash_rs.push_str(&format!("pub const SPLASH: [[&str; 10]; {}] = [\n", SPLASH_LINES.len()));
    for (i, en) in SPLASH_LINES.iter().enumerate() {
        splash_rs.push_str(&format!("    [\n        {en:?},\n"));
        for lang in &splash {
            splash_rs.push_str(&format!("        {:?},\n", lang[i]));
        }
        splash_rs.push_str("    ],\n");
    }
    splash_rs.push_str("];\n");

    // Invalidate the old cache stamp before overwriting any output so an interrupted write can never pass validation.
    match std::fs::remove_file(&key_file) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => panic!("remove {}: {e}", key_file.display()),
    }
    std::fs::write(out.join("i18n-keys.zlib"), keys_packed).expect("write i18n-keys.zlib");
    for (lang, vals_packed) in lang_blobs {
        std::fs::write(out.join(format!("i18n-{lang}.zlib")), vals_packed).expect("write i18n-<lang>.zlib");
    }
    std::fs::write(out.join("i18n-splash.rs"), splash_rs).expect("write i18n-splash.rs");
    std::fs::write(&key_file, key).expect("write i18n.key");
}
