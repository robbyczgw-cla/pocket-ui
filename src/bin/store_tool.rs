//! store-tool: maintains the pocket-store catalog on the build machine.
//!   store-tool keygen <private-key-file>          new key pair; prints the public key for store.rs
//!   store-tool sign <private-key-file> <catalog>  writes <catalog>.sig
//!   store-tool hash <file>                        SHA-256 for a catalog entry
//!   store-tool update <key> <update.json> app|hakux|os|sd_image|install_zip <version> <file> [url] [notes]
//!                                                  adds a release to the update channel and signs it
//!   store-tool mirror <key> <update.json> app|hakux|os|sd_image|install_zip <url> [url] [url]
//!   store-tool prefer <key> <update.json> app|hakux|os|sd_image|install_zip <url> [url] [url]
//!                                                  sets signed fallback/preferred URLs and signs again
//!   store-tool system <key> <update.json> --clear | <notes> --target <file.bosupd> <url> [mirrors...] [--target ...]
//!   store-tool list <update.json>                 one line per file it names: kind, version, size, sha256, url
//!                                                  (tab-separated, urls resolved; scripts/release-channel.sh --check)
//!   store-tool verify <file> [<private-key-file>]  checks <file>.sig against the key pocket-ui has built in (or
//!                                                  the public half of the given key); exit 1 when it doesn't match

use std::{fs, path::Path};
use serde_json::{json, Value};
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("keygen") if args.len() == 3 => {
            let mut seed = [0u8; 32];
            std::fs::File::open("/dev/urandom")
                .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut seed))
                .expect("read /dev/urandom");
            let key = SigningKey::from_bytes(&seed);
            std::fs::write(&args[2], seed).expect("write private key");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&args[2], std::fs::Permissions::from_mode(0o600));
            }
            let public: Vec<String> = key.verifying_key().to_bytes().iter().map(|b| format!("0x{b:02x}")).collect();
            println!("pub const PUBLIC_KEY: [u8; 32] = [{}];", public.join(", "));
        }
        Some("sign") if args.len() == 4 => sign(&args[2], std::path::Path::new(&args[3])),
        Some("hash") if args.len() == 3 => {
            let data = std::fs::read(&args[2]).expect("read file");
            println!("{}  {} bytes", pocket_ui::store::sha256_hex(&data), data.len());
        }
        // Puts a release into update.json and signs it again.
        Some("update") if (7..=9).contains(&args.len()) && matches!(args[4].as_str(), "app" | "hakux" | "os" | "sd_image" | "install_zip") => {
            let path = Path::new(&args[3]);
            let mut manifest = match fs::read(path) {
                Ok(bytes) => serde_json::from_slice(&bytes).expect("parse update.json"),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({"format": 1}),
                Err(e) => panic!("read update.json: {e}"),
            };
            let file = std::path::Path::new(&args[6]);
            let release = pocket_ui::update::Release {
                version: args[5].clone(),
                url: args.get(7).cloned().unwrap_or_else(|| file.file_name().unwrap().to_string_lossy().into_owned()),
                mirrors: Vec::new(),
                preferred_sources: Vec::new(),
                sha256: pocket_ui::store::sha256_file(file).expect("read release file"),
                size: std::fs::metadata(file).expect("release file").len(),
                notes: args.get(8).cloned().unwrap_or_default(),
            };
            println!("{} {} {}  {} bytes", args[4], release.version, release.sha256, release.size);
            manifest[&args[4]] = serde_json::to_value(release).unwrap();
            save(&args[2], path, &manifest);
        }
        // Only edit the selected member. Other platforms and future clients may know more fields.
        Some("mirror" | "prefer") if (6..=8).contains(&args.len()) => {
            let path = Path::new(&args[3]);
            let mut manifest: Value = serde_json::from_slice(&fs::read(path).expect("read manifest")).expect("parse manifest");
            assert!(matches!(args[4].as_str(), "app" | "hakux" | "os" | "sd_image" | "install_zip"), "unknown release kind");
            let rel = manifest.get_mut(&args[4]).filter(|r| r.is_object()).expect("release is missing");
            assert!(
                args[5..].iter().all(|u| u.starts_with("https://") || u.starts_with("file://")),
                "sources must use https"
            );
            let field = if args[1] == "prefer" { "preferred_sources" } else { "mirrors" };
            rel[field] = json!(&args[5..]);
            let release: pocket_ui::update::Release = serde_json::from_value(rel.clone()).expect("invalid release");
            assert!(release.download_urls("").len() <= 4, "at most four distinct signed sources");
            save(&args[2], path, &manifest);
        }
        Some("system") if args.len() >= 5 => {
            if let Err(e) = system(&args[2], Path::new(&args[3]), &args[4..]) {
                eprintln!("store-tool system: {e}");
                std::process::exit(1);
            }
        }
        Some("list") if args.len() == 3 => {
            let bytes = fs::read(&args[2]).expect("read update.json");
            let manifest: pocket_ui::update::Manifest = serde_json::from_slice(&bytes).expect("parse update.json");
            let entries = [
                ("app", &manifest.app),
                ("hakux", &manifest.hakux),
                ("os", &manifest.os),
                ("sd_image", &manifest.sd_image),
                ("install_zip", &manifest.install_zip),
            ];
            for (kind, rel) in entries {
                if let Some(r) = rel {
                    for url in r.download_urls(&args[2]) {
                        println!("{kind}\t{}\t{}\t{}\t{}", r.version, r.size, r.sha256, url);
                    }
                }
            }
            let raw: Value = serde_json::from_slice(&bytes).unwrap();
            let system = &raw["system"];
            if let Some(targets) = system["targets"].as_object() {
                for (id, t) in targets {
                    let version = system["version"].as_str().expect("system version");
                    let size = t["size"].as_u64().expect("system size");
                    let sha = t["sha256"].as_str().expect("system sha256");
                    for url in std::iter::once(&t["url"]).chain(t["mirrors"].as_array().into_iter().flatten()) {
                        println!("system/{id}\t{version}\t{size}\t{sha}\t{}", url.as_str().expect("system URL"));
                    }
                }
            }
        }
        Some("verify") if (3..=4).contains(&args.len()) => {
            let public = match args.get(3) {
                Some(key_file) => SigningKey::from_bytes(&read_seed(key_file)).verifying_key().to_bytes(),
                None => pocket_ui::store::PUBLIC_KEY,
            };
            let data = std::fs::read(&args[2]).expect("read file");
            let sig = std::fs::read_to_string(format!("{}.sig", args[2])).unwrap_or_default();
            match pocket_ui::store::verify_signed(&data, &sig, &public) {
                Ok(()) => println!("verified {}", args[2]),
                Err(e) => {
                    let whose = if args.len() == 4 {
                        "the given key"
                    } else {
                        "the key built into pocket-ui (store::PUBLIC_KEY)"
                    };
                    eprintln!("{}: {e} with {whose}", args[2]);
                    std::process::exit(1);
                }
            }
        }
        _ => {
            eprintln!(
                "usage: store-tool keygen <key> | sign <key> <catalog.json> | hash <file> | verify <file> [<key>] | list <update.json>\n       \
                 store-tool update <key> <update.json> app|hakux|os|sd_image|install_zip <version> <file> [url] [notes]\n       store-tool system <key> <update.json> --clear | <notes> --target <file.bosupd> <url> [mirrors...] [--target ...]\n       store-tool mirror|prefer <key> <update.json> app|hakux|os|sd_image|install_zip <url> [url] [url]"
            );
            std::process::exit(2);
        }
    }
}

fn save(key: &str, path: &Path, manifest: &Value) {
    assert_eq!(manifest["format"], 1, "unsupported manifest format");
    if manifest["target"] == "baseos-h700" {
        assert!(manifest.get("os").is_none(), "BaseOS forbids os");
    }
    let bytes = serde_json::to_vec_pretty(manifest).unwrap();
    serde_json::from_slice::<pocket_ui::update::Manifest>(&bytes).expect("invalid manifest");
    let key = SigningKey::from_bytes(&read_seed(key));
    fs::write(path, &bytes).expect("write update.json");
    write_signature(&key, path, &bytes);
}

/// Writes `<file>.sig`: the base64 Ed25519 signature of the file's exact bytes.
fn sign(key_file: &str, file: &std::path::Path) {
    let seed = read_seed(key_file);
    let data = std::fs::read(file).expect("read file to sign");
    write_signature(&SigningKey::from_bytes(&seed), file, &data);
}

fn write_signature(key: &SigningKey, file: &Path, data: &[u8]) {
    let sig = key.sign(data);
    std::fs::write(
        format!("{}.sig", file.display()),
        base64::engine::general_purpose::STANDARD.encode(sig.to_bytes()),
    )
    .expect("write signature");
    println!("signed {}", file.display());
}

/// The 32-byte private key file that `keygen` writes.
fn read_seed(key_file: &str) -> [u8; 32] {
    std::fs::read(key_file).expect("read private key").try_into().expect("32-byte key file")
}

const MAX_ARCHIVE: usize = 544 << 20;
const MODELS: &[&str] = &[
    "rg28xx", "rg34xx", "rg34xxsp", "rg35xxh", "rg35xxplus", "rg35xxpro", "rg35xxsp",
    "rg40xxh", "rg40xxv", "rgcubexx", "rgsp",
];

#[derive(serde::Deserialize)]
struct Description {
    kind: String,
    target: String,
    version: String,
    build: String,
    min_app: String,
    from: Vec<String>,
    image_sha256: String,
    native_generation: String,
    manifest_sha256: String,
    manifest_size: u64,
    rootfs_gz_sha256: String,
    rootfs_gz_size: u64,
}

fn version(s: &str) -> bool {
    version_number(s) && s != "1.7.0" && !s.starts_with("1.7.0.")
}

fn version_number(s: &str) -> bool {
    matches!(s.matches('.').count(), 2 | 3)
        && s.split('.').all(|n| n.parse::<u32>().is_ok_and(|v| v.to_string() == n))
}

fn digest(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn source(url: &str) -> bool {
    let Some((host, path)) = url.strip_prefix("https://").and_then(|u| u.split_once('/')) else { return false };
    let name = match host.split_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|n| n > 0) => name,
        Some(_) => return false,
        None => host,
    };
    let host = name.to_ascii_lowercase();
    !["pocketui.xyz", "vercel.app"].iter().any(|site| host == *site || host.ends_with(&format!(".{site}")))
        && !path.split('?').next().unwrap().trim_matches('/').is_empty() && !url.contains(['\\', '#', '{', '}', '[', ']'])
        && url.bytes().all(|b| b.is_ascii_graphic())
        && name.split('.').all(|label| !label.is_empty() && !label.starts_with('-') && !label.ends_with('-')
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

type ToolResult<T> = Result<T, Box<dyn std::error::Error>>;

// Consume exactly one regular ustar member. No extraction, path resolution or extended headers.
fn member<'a>(tar: &mut &'a [u8], name: &str, limit: usize) -> ToolResult<&'a [u8]> {
    let h = tar.get(..512).ok_or("short ustar header")?;
    let octal = |raw: &[u8]| -> ToolResult<usize> {
        Ok(usize::from_str_radix(std::str::from_utf8(raw)?.trim_end_matches(['\0', ' ']), 8)?)
    };
    let sum = h[..148].iter().chain(&h[156..]).map(|&b| b as usize).sum::<usize>() + 8 * 32;
    let size = octal(&h[124..136])?;
    if octal(&h[148..156])? != sum || !h.starts_with(name.as_bytes()) || h[name.len()..100].iter().any(|&b| b != 0)
        || h[156] != b'0' || &h[257..265] != b"ustar\x0000" || h[345..500].iter().any(|&b| b != 0)
        || !(1..=limit).contains(&size) {
        return Err(format!("invalid ustar entry for {name}").into());
    }
    let end = 512 + size;
    let padded = end.next_multiple_of(512);
    if tar.get(end..padded).ok_or("short payload")?.iter().any(|&b| b != 0) {
        return Err("invalid member padding".into());
    }
    let data = &tar[512..end];
    *tar = &tar[padded..];
    Ok(data)
}

fn inspect(bytes: &[u8], public: &[u8; 32]) -> ToolResult<Description> {
    use pocket_ui::store::sha256_hex;
    let mut tar = bytes;
    let manifest = member(&mut tar, "manifest", 4096)?;
    let json = member(&mut tar, "pocket-ui-system.json", 16384)?;
    let sig = member(&mut tar, "pocket-ui-system.sig", 256)?;
    pocket_ui::store::verify_signed(json, std::str::from_utf8(sig)?, public)?;
    let d: Description = serde_json::from_slice(json)?;
    let (base, n) = d.version.rsplit_once('.').ok_or("missing system revision")?;
    if d.kind != "pocket-ui-system/1" || !MODELS.contains(&d.target.as_str())
        || !version(&d.version) || base.matches('.').count() != 2 || n == "0"
        || d.build != format!("v{base}-pocket.{n}") || !version_number(&d.min_app)
        || d.from.is_empty() || !d.from.iter().all(|v| version(v))
        || !digest(&d.image_sha256) || !digest(&d.native_generation) || d.native_generation == "0".repeat(64)
        || d.manifest_size != manifest.len() as u64 || d.manifest_sha256 != sha256_hex(manifest) {
        return Err("invalid signed system description".into());
    }
    let text = std::str::from_utf8(manifest)?;
    let required = [
        ("format", "baseos-update/1"), ("target", &d.target), ("version", &d.version), ("build", &d.build),
        ("slot-sectors", "1048576"), ("image-size", "536870912"),
        ("image-sha256", &d.image_sha256), ("native-generation", &d.native_generation),
    ];
    if text.contains(['\r', '\0']) || text.lines().count() != required.len()
        || !required.iter().all(|pair| text.lines().any(|l| l.split_once('=') == Some(*pair))) {
        return Err("manifest differs from the signed description or H700 layout".into());
    }
    let gz = member(&mut tar, "rootfs.img.gz", MAX_ARCHIVE)?;
    if gz.len() as u64 != d.rootfs_gz_size || sha256_hex(gz) != d.rootfs_gz_sha256 {
        return Err("compressed rootfs mismatch".into());
    }
    member(&mut tar, "baseos-update", 1 << 20)?;
    if bytes.len() % 512 != 0 || !(1024..=65536).contains(&tar.len()) || tar.iter().any(|&b| b != 0) {
        return Err("invalid end of archive".into());
    }
    Ok(d)
}

fn system(key: &str, path: &Path, args: &[String]) -> ToolResult<()> {
    use std::io::Read;
    let public = SigningKey::from_bytes(&read_seed(key)).verifying_key().to_bytes();
    let raw = fs::read(path)?;
    pocket_ui::store::verify_signed(&raw, &fs::read_to_string(format!("{}.sig", path.display()))?, &public)?;
    let mut list: Value = serde_json::from_slice(&raw)?;
    if list["format"] != 1 || list["target"] != "baseos-h700" || list.get("os").is_some() || !list["app"].is_object() {
        return Err("expected a signed BaseOS app list without os".into());
    }
    if args == ["--clear"] {
        list.as_object_mut().unwrap().remove("system");
    } else {
        let notes = &args[0];
        if notes.trim().is_empty() || args.get(1).map(String::as_str) != Some("--target") {
            return Err("expected notes followed by --target FILE URL [MIRROR ...]".into());
        }
        let mut common = Value::Null;
        let mut targets = serde_json::Map::new();
        for group in args[2..].split(|a| a == "--target") {
            if !(2..=5).contains(&group.len()) || !group[1..].iter().all(|s| source(s)) {
                return Err("expected a file, an HTTPS URL and up to three HTTPS mirrors".into());
            }
            // Hash the same bytes we inspect, even if a build replaces the file during signing.
            let file = Path::new(&group[0]);
            let mut bytes = Vec::new();
            fs::File::open(file)?.take(MAX_ARCHIVE as u64 + 1).read_to_end(&mut bytes)?;
            if bytes.len() > MAX_ARCHIVE { return Err("oversized system archive".into()); }
            let d = inspect(&bytes, &public)?;
            let name = format!("pocket-ui-system-{}-{}.bosupd", d.version, d.target);
            if file.file_name() != Some(name.as_ref()) { return Err(format!("expected {name}").into()); }
            let header = json!({"kind":"baseos-bosupd/1", "version":d.version, "build":d.build,
                                "from":d.from, "min_app":d.min_app, "notes":notes});
            if !common.is_null() && common != header { return Err("mixed system releases".into()); }
            common = header;
            let target = json!({"url":group[1], "mirrors":&group[2..], "size":bytes.len(),
                                "sha256":pocket_ui::store::sha256_hex(&bytes),
                                "image_sha256":d.image_sha256, "native_generation":d.native_generation});
            if targets.insert(d.target, target).is_some() { return Err("duplicate H700 target".into()); }
        }
        common["targets"] = Value::Object(targets);
        list["system"] = common;
    }
    save(key, path, &list);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_require_an_https_host_and_path() {
        assert!(source("https://example.org:443/payload.bosupd"));
        for url in ["file:///tmp/x", "http://example.org/x", "https:///x", "https://e:0/x",
                    "https://user@host/x", "https://host", "https://host/x\ny",
                    "https://pocketui.xyz/x", "https://example.vercel.app/x", "https://host/?x"] {
            assert!(!source(url), "{url}");
        }
    }

    #[test]
    fn withdrawn_system_versions_are_never_accepted() {
        for v in ["1.7.0", "1.7.0.1", "1.7.0.42"] {
            assert!(!version(v), "{v}");
        }
        assert!(version("1.7.2") && version("1.7.2.1"));
    }

    #[test]
    fn numbers_match_the_system_reader() {
        assert!(version("1.7.2.1") && version("1.0.1"));
        for s in ["1.0", "1.0.0.1.1", "01.0.0", "1.0.0-rc", "1.2.3.4294967296"] { assert!(!version(s)); }
    }

    #[cfg(feature = "brick")]
    #[test]
    fn every_baseos_model_can_be_listed() {
        let models = pocket_ui::baseos::TARGETS;
        assert_eq!(models.len(), MODELS.len());
        for (target, _, _) in models { assert!(MODELS.contains(target)); }
    }
}
