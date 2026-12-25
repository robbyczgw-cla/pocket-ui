//! The same signed release format, channel selection and SemVer-aware version ordering on Linux and Android.
use serde::{Deserialize, Serialize};

/// Opt-in update track persisted in `settings.json` (`Settings::update_channel`).
/// `Stable` is the default and never queries beta feeds.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Beta,
}

impl UpdateChannel {
    pub const ALL: [UpdateChannel; 2] = [UpdateChannel::Stable, UpdateChannel::Beta];

    pub fn is_stable(&self) -> bool {
        *self == UpdateChannel::Stable
    }

    pub fn is_beta(&self) -> bool {
        *self == UpdateChannel::Beta
    }

    pub fn label(self) -> &'static str {
        match self {
            UpdateChannel::Stable => "Stable",
            UpdateChannel::Beta => "Beta",
        }
    }

    pub fn toggled(self) -> UpdateChannel {
        match self {
            UpdateChannel::Stable => UpdateChannel::Beta,
            UpdateChannel::Beta => UpdateChannel::Stable,
        }
    }
}

/// Official signed stable feed URLs on pocketui.xyz.
pub const STABLE_URL_ROCKNIX: &str = "https://pocketui.xyz/updates/stable/update.json";
pub const STABLE_URL_BRICK: &str = "https://pocketui.xyz/updates/brick/update.json";
pub const STABLE_URL_DARKOS: &str = "https://pocketui.xyz/updates/darkos/update.json";
pub const STABLE_URL_BASEOS: &str = "https://pocketui.xyz/updates/baseos/update.json";
pub const STABLE_URL_ANDROID: &str = "https://pocketui.xyz/updates/android/update.json";

/// Signed opt-in beta feeds hosted on GitHub Releases (never on Vercel).
/// GitHub Releases asset names are flat (no subfolders), so each platform channel keeps its own
/// `<platform>-update.json` and `<platform>-update.json.sig` signed with the same Ed25519 key.
pub const BETA_FEED_BASE: &str = "https://github.com/robbyczgw-cla/pocket-ui/releases/download/beta-feeds";
pub const BETA_URL_STABLE: &str = "https://github.com/robbyczgw-cla/pocket-ui/releases/download/beta-feeds/stable-update.json";
pub const BETA_URL_BRICK: &str = "https://github.com/robbyczgw-cla/pocket-ui/releases/download/beta-feeds/brick-update.json";
pub const BETA_URL_DARKOS: &str = "https://github.com/robbyczgw-cla/pocket-ui/releases/download/beta-feeds/darkos-update.json";
pub const BETA_URL_BASEOS: &str = "https://github.com/robbyczgw-cla/pocket-ui/releases/download/beta-feeds/baseos-update.json";
pub const BETA_URL_ANDROID: &str = "https://github.com/robbyczgw-cla/pocket-ui/releases/download/beta-feeds/android-update.json";

/// Error shown when a manifest signature is missing, invalid, or signed by an unknown key.
pub const NOT_SIGNED: &str = "The update list isn't signed by us. Nothing was changed.";

/// Maps an official public stable feed URL to its matching signed GitHub Releases beta feed URL.
/// Custom overrides (`settings.json` `update_url`, `file://`, test/QA channels) return `None` so tests and
/// custom channels never query public GitHub beta feeds unexpectedly.
pub fn beta_url_for(stable_url: &str) -> Option<&'static str> {
    match stable_url {
        STABLE_URL_ROCKNIX => Some(BETA_URL_STABLE),
        STABLE_URL_BRICK => Some(BETA_URL_BRICK),
        STABLE_URL_DARKOS => Some(BETA_URL_DARKOS),
        STABLE_URL_BASEOS => Some(BETA_URL_BASEOS),
        STABLE_URL_ANDROID => Some(BETA_URL_ANDROID),
        _ => None,
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Release {
    pub version: String,
    /// Absolute, or relative to update.json.
    pub url: String,
    /// Additional signed sources, tried in order after `url`, with exactly the same size and SHA-256.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirrors: Vec<String>,
    /// Signed sources preferred by new clients. Older clients keep using `url`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preferred_sources: Vec<String>,
    pub sha256: String,
    pub size: u64,
    #[serde(default)]
    pub notes: String,
}

impl Release {
    /// The distinct signed sources in attempt order. Resolve before deduplicating so
    /// an absolute mirror of the relative primary does not consume another attempt.
    pub fn download_urls(&self, manifest_url: &str) -> Vec<String> {
        let mut urls = Vec::new();
        for source in self.preferred_sources.iter().chain(std::iter::once(&self.url)).chain(&self.mirrors) {
            let url = resolve(manifest_url, source);
            if !urls.contains(&url) {
                urls.push(url);
            }
        }
        urls
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SystemTarget {
    pub(crate) url: String,
    #[serde(default)]
    pub(crate) mirrors: Vec<String>,
    pub(crate) size: u64,
    pub(crate) sha256: String,
    pub(crate) image_sha256: String,
    pub(crate) native_generation: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SystemFeed {
    pub(crate) kind: String,
    pub(crate) version: String,
    pub(crate) build: String,
    pub(crate) min_app: String,
    pub(crate) from: Vec<String>,
    #[serde(default)]
    pub(crate) notes: String,
    pub(crate) targets: std::collections::BTreeMap<String, SystemTarget>,
    // Only the signed reader can attest a feed. Never trust a cached or reserialized list.
    #[serde(skip)]
    verified: bool,
    #[serde(skip)]
    pub(crate) selected: Option<String>,
}

impl SystemFeed {
    pub(crate) fn verified(&self) -> bool { self.verified }
}

pub(crate) fn system_number(version: &str) -> Option<[u32; 4]> {
    let parts: Vec<_> = version.split('.').collect();
    if !(3..=4).contains(&parts.len()) { return None; }
    let mut number = [0; 4];
    for (i, part) in parts.iter().enumerate() {
        number[i] = part.parse().ok()?;
        if number[i].to_string() != *part { return None; }
    }
    Some(number)
}

// A malformed optional extension must not suppress a valid app update.
fn read_system<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<SystemFeed>, D::Error> {
    let raw = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(raw).ok())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    #[serde(default)]
    pub app: Option<Release>,
    #[serde(default, deserialize_with = "read_system", skip_serializing_if = "Option::is_none")]
    pub system: Option<SystemFeed>,
    /// Optional hakuX Xbox core package for ROCKNIX handhelds that can run Xbox (`hakux::supported`).
    /// Weak devices ignore it; capable devices download and install it when missing, damaged or older.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hakux: Option<Release>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<Release>,
    /// The SD card image and the install package for a ROCKNIX card, for people (the website's download page, a
    /// checksum to compare); a device ignores both. docs/UPDATE-CHANNEL.md.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sd_image: Option<Release>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_zip: Option<Release>,
}

/// The APK's own version, as Android's app info shows it: `android:versionName` of android/AndroidManifest.xml, which
/// scripts/android/build-apk.sh writes before it builds the libraries (so the release's "0.4.0-android.3", not the crates'
/// Cargo versions). About and the RetroAchievements User-Agent on Android say this.
pub fn android_version_name() -> &'static str {
    const MANIFEST: &str = include_str!("../../android/AndroidManifest.xml");
    const KEY: &str = "android:versionName=\"";
    MANIFEST.split_once(KEY).and_then(|(_, rest)| rest.split_once('"')).map_or("unknown", |(v, _)| v)
}

/// True only for an official public release APK built by `scripts/android/release-apk.sh` (`POCKETUI_ANDROID_RELEASE=1`,
/// `xyz.pocketui.app`, not debuggable): QA packages (including `ANDROID_QA_VERSION` builds) never count in usage numbers.
pub fn android_is_release_apk() -> bool {
    const MANIFEST: &str = include_str!("../../android/AndroidManifest.xml");
    option_env!("POCKETUI_ANDROID_RELEASE").is_some()
        && MANIFEST.contains("package=\"xyz.pocketui.app\"")
        && MANIFEST.contains("android:debuggable=\"false\"")
        && android_version_name() != "unknown"
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum PreToken {
    Num(u64),
    Text(String),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum SuffixRank {
    /// SemVer pre-release (sorts strictly before the final release of the same core version).
    /// `stage`: 0=dev, 1=alpha, 2=beta, 3=pre/preview, 4=rc.
    PreRelease(u8, Vec<PreToken>),
    /// Plain release (`0.12.0`), or a non-numeric local/metadata tag (`0.1.0-local`, `0.3.0+dev`).
    Final,
    /// Post-release / platform build counter (`0.11.0-android.1`, `0.6.0-darkos-1`, `0.2.1-brick.8`).
    PostBuild(Vec<u64>),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct VersionKey {
    core: Vec<u64>,
    suffix: SuffixRank,
}

fn prerelease_stage(token: &str) -> Option<u8> {
    match token {
        "dev" => Some(0),
        "alpha" => Some(1),
        "beta" => Some(2),
        "pre" | "preview" => Some(3),
        "rc" => Some(4),
        _ => None,
    }
}

/// Splits a compact pre-release segment such as `"rc1"` or `"beta12"` into `("rc", "1")`.
fn split_compact_prerelease(seg: &str) -> Option<(&str, &str)> {
    for prefix in ["preview", "alpha", "beta", "dev", "pre", "rc"] {
        if let Some(rest) = seg.strip_prefix(prefix) {
            if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
                return Some((prefix, rest));
            }
        }
    }
    None
}

fn numeric_groups(s: &str) -> Vec<u64> {
    s.split(|c: char| !c.is_ascii_digit())
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.parse().ok())
        .collect()
}

fn parse_version_key(raw: &str) -> VersionKey {
    let trimmed = raw.trim();
    // SemVer build metadata (`+...`) has no precedence effect (`0.3.0+dev` == `0.3.0`).
    let without_meta = trimmed.split_once('+').map_or(trimmed, |(before, _)| before);
    let (core_str, suffix_opt) = match without_meta.split_once('-') {
        Some((c, r)) => (c, Some(r)),
        None => (without_meta, None),
    };
    let core = numeric_groups(core_str);
    let suffix = match suffix_opt {
        None => SuffixRank::Final,
        Some(s) => {
            let mut tokens: Vec<String> = Vec::new();
            for part in s.split(['.', '-']).filter(|p| !p.is_empty()) {
                let lower = part.to_ascii_lowercase();
                if let Some((tag, digits)) = split_compact_prerelease(&lower) {
                    tokens.push(tag.to_string());
                    tokens.push(digits.to_string());
                } else {
                    tokens.push(lower);
                }
            }
            if let Some((pos, stage)) = tokens.iter().enumerate().find_map(|(i, t)| prerelease_stage(t).map(|st| (i, st))) {
                let rest = tokens[pos + 1..]
                    .iter()
                    .chain(tokens[..pos].iter())
                    .map(|t| match t.parse::<u64>() {
                        Ok(n) if t.bytes().all(|b| b.is_ascii_digit()) => PreToken::Num(n),
                        _ => PreToken::Text(t.clone()),
                    })
                    .collect();
                SuffixRank::PreRelease(stage, rest)
            } else {
                let nums = numeric_groups(s);
                if nums.is_empty() {
                    SuffixRank::Final
                } else {
                    SuffixRank::PostBuild(nums)
                }
            }
        }
    };
    VersionKey { core, suffix }
}

/// True when `candidate` is a later version than `current`:
/// - Core numeric groups compare first (`0.10.0 > 0.9.3`, `20261101 > 20261001`, `0.3.0.1 > 0.3.0`).
/// - SemVer pre-releases sort strictly below the final release (`0.12.0 > 0.12.0-rc.2 > 0.12.0-rc.1 > 0.12.0-beta.2 > 0.12.0-beta.1 > 0.11.0`).
/// - Post-release platform counters (`-android.N`, `-darkos-N`, `-brick.N`) sort above pre-releases and plain base releases (`0.11.0-android.2 > 0.11.0-android.1 > 0.11.0-rc.1`, `0.6.0-darkos-1 > 0.6.0`).
/// - Build metadata (`+...`) and non-numeric local markers (`-local`) do not outrank the release.
pub fn newer(candidate: &str, current: &str) -> bool {
    parse_version_key(candidate) > parse_version_key(current)
}

/// True when an error indicates a signature, protocol or manifest integrity failure that must fail closed
/// rather than silently falling back to another feed.
fn is_integrity_error(msg: &str) -> bool {
    msg.contains("isn't signed by us")
        || msg.starts_with("update list:")
        || msg.contains("not for the dArkOS port")
        || msg.contains("Android update list is invalid")
        || msg.contains("isn't https")
        || msg.contains("start with https://")
}

/// Chooses the newer signed offer between `stable` and `beta`.
/// Ties and missing beta app entries prefer `stable`, so Beta testers automatically return to the final Stable release.
pub fn select_newer(stable: (Manifest, String), beta: (Manifest, String)) -> (Manifest, String) {
    let beta_wins = match (stable.0.app.as_ref(), beta.0.app.as_ref()) {
        (Some(s), Some(b)) => newer(&b.version, &s.version),
        (None, Some(_)) => true,
        _ => false,
    };
    if beta_wins { beta } else { stable }
}

/// Fetches the signed manifest for `channel`:
/// - `Stable` fetches `stable_url` only and never contacts `beta_url`.
/// - `Beta` fetches both `stable_url` and `beta_url` (when present), verifies both identically through `fetch`,
///   fails closed on any signature or format integrity error, falls back cleanly when one feed is 404 or unreachable,
///   and picks the newer version between Stable and Beta.
pub fn fetch_channel<E, F>(
    channel: UpdateChannel,
    stable_url: &str,
    beta_url: Option<&str>,
    mut fetch: F,
) -> Result<(Manifest, String), E>
where
    E: AsRef<str>,
    F: FnMut(&str) -> Result<Manifest, E>,
{
    // Resolve each system source against its own list before choosing the app's base URL.
    let mut fetch = |url: &str| fetch(url).map(|mut list| {
        if let Some(feed) = &mut list.system {
            for target in feed.targets.values_mut() {
                for src in std::iter::once(&mut target.url).chain(&mut target.mirrors) {
                    *src = resolve(url, src);
                }
            }
        }
        list
    });
    let Some(b_url) = (channel == UpdateChannel::Beta).then_some(beta_url).flatten() else {
        return fetch(stable_url).map(|m| (m, stable_url.to_string()));
    };
    let stable = fetch(stable_url);
    let beta = fetch(b_url);
    match (stable, beta) {
        (Ok(mut s), Ok(mut b)) => {
            let system = [b.system.take(), s.system.take()].into_iter().flatten()
                .filter(|f| f.verified()).max_by_key(|f| system_number(&f.version));
            let (mut list, source) = select_newer((s, stable_url.to_string()), (b, b_url.to_string()));
            list.system = system;
            Ok((list, source))
        }
        (Ok(s), Err(be)) => {
            if is_integrity_error(be.as_ref()) { Err(be) } else { Ok((s, stable_url.to_string())) }
        }
        (Err(se), Ok(b)) => {
            if is_integrity_error(se.as_ref()) { Err(se) } else { Ok((b, b_url.to_string())) }
        }
        (Err(se), Err(be)) => {
            if is_integrity_error(se.as_ref()) {
                Err(se)
            } else if is_integrity_error(be.as_ref()) {
                Err(be)
            } else {
                Err(se)
            }
        }
    }
}

/// `url` as given when absolute, otherwise next to `manifest_url`.
pub fn resolve(manifest_url: &str, url: &str) -> String {
    if url.contains("://") {
        url.to_string()
    } else {
        let base = manifest_url.rsplit_once('/').map_or(manifest_url, |(b, _)| b);
        format!("{base}/{url}")
    }
}

pub fn parse_manifest(json: &[u8], sig_b64: &str, key: &[u8; 32]) -> Result<Manifest, String> {
    crate::signed_data::verify_signed(json, sig_b64, key).map_err(|_| NOT_SIGNED.to_string())?;
    let mut manifest: Manifest = serde_json::from_slice(json).map_err(|e| format!("update list: {e}"))?;
    if manifest.format != 1 {
        return Err(format!("update list: unsupported format {}", manifest.format));
    }
    if let Some(feed) = &mut manifest.system {
        #[derive(Deserialize)]
        struct Header { target: Option<String> }
        let baseos = serde_json::from_slice::<Header>(json).is_ok_and(|h| h.target.as_deref() == Some("baseos-h700"));
        if baseos && manifest.os.is_none() && feed.kind == "baseos-bosupd/1"
            && system_number(&feed.version).is_some_and(|v| v[3] > 0) {
            feed.verified = true;
        } else {
            manifest.system = None;
        }
    }
    Ok(manifest)
}

/// Android's signed list (`updates/android/update.json` and its `.sig`), read through the app's Wi-Fi-only reader
/// (`UpdateInstaller.read`): the handheld view's Updates page and quiet shelf look share it.
#[cfg(target_os = "android")]
pub fn android_fetch(url: &str) -> Result<Manifest, String> {
    let read = |url: &str, limit: &str| -> Result<String, String> {
        let result = crate::platform::android::strings("updateRead", &[url, limit])?;
        result.strip_prefix("OK\n").map(String::from).ok_or_else(|| result.strip_prefix("ERR\n").unwrap_or("Couldn't reach the update server. Check Wi-Fi.").to_string())
    };
    let json = read(url, "1048576")?;
    let signature = read(&format!("{url}.sig"), "1024").map_err(|e| {
        if e.starts_with("No updates published yet.") { NOT_SIGNED.to_string() } else { e }
    })?;
    let manifest = parse_manifest(json.as_bytes(), &signature, &crate::signed_data::PUBLIC_KEY)?;
    android_offer(&manifest, url)?;
    Ok(manifest)
}

/// Quiet, bounded anonymous usage check on Android through the same Wi-Fi-only HTTPS reader (`UpdateInstaller.read`).
#[cfg(target_os = "android")]
pub fn android_usage_ping(url: &str) -> bool {
    url.starts_with("https://")
        && crate::platform::android::strings("updateRead", &[url, "4096"]).is_ok_and(|r| r.starts_with("OK\n"))
}

/// Android can install only one bounded APK from this separate channel. Never interpret an OS entry as an APK.
pub fn android_offer(manifest: &Manifest, url: &str) -> Result<(), String> {
    let bad = || "The Android update list is invalid. Nothing was installed.".to_string();
    if manifest.format != 1 { return Err(bad()); }
    if let Some(app) = &manifest.app {
        if app.size == 0 || app.size > 100_000_000 || app.sha256.len() != 64 || !app.sha256.bytes().all(|b| b.is_ascii_hexdigit())
            || app.version.is_empty() || app.version.len() > 64 || !app.version.bytes().all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
            || app.notes.len() > 4096 || app.download_urls(url).len() > 4 { return Err(bad()); }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest_for(version: &str) -> Manifest {
        Manifest {
            format: 1,
            app: Some(Release {
                version: version.into(),
                url: format!("pocket-ui-{version}.tar.gz"),
                mirrors: Vec::new(),
                preferred_sources: Vec::new(),
                sha256: "a".repeat(64),
                size: 1234,
                notes: String::new(),
            }),
            ..Default::default()
        }
    }

    #[test]
    fn semver_prerelease_android_darkos_brick_and_date_ordering() {
        // Revert-proof core SemVer pre-release pairs (the old numeric-only newer() inverted these).
        assert!(newer("0.12.0", "0.12.0-rc.1"));
        assert!(!newer("0.12.0-rc.1", "0.12.0"));
        assert!(newer("0.12.0-rc.2", "0.12.0-rc.1"));
        assert!(!newer("0.12.0-rc.1", "0.12.0-rc.2"));
        assert!(newer("0.11.0-android.1", "0.11.0-rc.1"));
        assert!(!newer("0.11.0-rc.1", "0.11.0-android.1"));

        // Full ascending chain: every later item must be strictly newer than every earlier item (strict weak ordering).
        let chain = [
            "0.9.3",
            "0.10.0",
            "0.11.0-dev",
            "0.11.0-alpha.1",
            "0.11.0-beta.1",
            "0.11.0-beta.2",
            "0.11.0-beta.10",
            "0.11.0-pre.1",
            "0.11.0-rc.1",
            "0.11.0-rc.2",
            "0.11.0",
            "0.11.0-android.1",
            "0.11.0-android.2",
            "0.11.0-android.6",
            "0.12.0-alpha.1",
            "0.12.0-beta.1",
            "0.12.0-beta.1-android.1",
            "0.12.0-beta.1-android.2",
            "0.12.0-beta.2",
            "0.12.0-rc.1",
            "0.12.0-rc.1-android.1",
            "0.12.0-rc.2",
            "0.12.0",
            "0.12.0-android.1",
            "0.12.0.1",
            "0.12.1",
            "1.0.0",
        ];
        for (i, a) in chain.iter().enumerate() {
            assert!(!newer(a, a), "irreflexive: {a}");
            for (j, b) in chain.iter().enumerate() {
                assert_eq!(newer(a, b), i > j, "expected newer({a:?}, {b:?}) == {}", i > j);
            }
        }

        // Compact prerelease forms (`rc1`, `beta2`) and case-insensitivity.
        assert!(newer("0.12.0", "0.12.0-rc1") && !newer("0.12.0-rc1", "0.12.0"));
        assert!(newer("0.12.0-rc2", "0.12.0-rc1") && newer("0.12.0-rc.2", "0.12.0-rc1"));
        assert!(!newer("0.12.0-rc1", "0.12.0-rc.1") && !newer("0.12.0-rc.1", "0.12.0-rc1"));
        assert!(newer("0.12.0-RC.2", "0.12.0-beta.9"));

        // Existing OS date, dArkOS, Brick, build metadata, and local compatibility.
        assert!(newer("20261101", "20261001") && !newer("20261001", "20261101"));
        assert!(newer("0.6.0-darkos-1", "0.6.0") && !newer("0.6.0", "0.6.0-darkos-1"));
        assert!(newer("0.6.0-darkos-2", "0.6.0-darkos-1"));
        assert!(newer("0.6.1", "0.6.0-darkos-1"));
        assert!(newer("0.2.1-brick.8", "0.2.1") && newer("0.2.2", "0.2.1-brick.8"));
        assert!(newer("0.3.0.1", "0.3.0") && newer("0.3.1", "0.3.0.1"));
        assert!(!newer("0.1.0", "0.1.0-local") && !newer("0.1.0-local", "0.1.0"));
        assert!(!newer("0.12.0", "0.12.0+build.5") && !newer("0.12.0+build.5", "0.12.0"));
        assert!(!newer("", "0.12.0") && newer("0.12.0", ""));
    }

    #[test]
    fn beta_feed_urls_map_all_five_official_channels_to_github_releases() {
        assert_eq!(beta_url_for(STABLE_URL_ROCKNIX), Some(BETA_URL_STABLE));
        assert_eq!(beta_url_for(STABLE_URL_BRICK), Some(BETA_URL_BRICK));
        assert_eq!(beta_url_for(STABLE_URL_DARKOS), Some(BETA_URL_DARKOS));
        assert_eq!(beta_url_for(STABLE_URL_BASEOS), Some(BETA_URL_BASEOS));
        assert_eq!(beta_url_for(STABLE_URL_ANDROID), Some(BETA_URL_ANDROID));
        let all = [BETA_URL_STABLE, BETA_URL_BRICK, BETA_URL_DARKOS, BETA_URL_BASEOS, BETA_URL_ANDROID];
        let tag_prefix = format!("{BETA_FEED_BASE}/");
        for (i, url) in all.iter().enumerate() {
            assert!(url.starts_with(&tag_prefix), "{url}");
            // Guard: GitHub Releases asset names after `releases/download/<tag>/` cannot contain `/`.
            let after_download = url
                .split_once("/releases/download/")
                .and_then(|(_, rest)| rest.split_once('/'))
                .map(|(_, asset)| asset)
                .unwrap_or_else(|| panic!("not a GitHub Releases download URL: {url}"));
            assert!(!after_download.is_empty() && !after_download.contains('/'), "GitHub Releases asset name must be flat: {url}");
            assert!(after_download.ends_with("-update.json"), "{url}");
            let sig_asset = format!("{after_download}.sig");
            assert!(!sig_asset.contains('/'), "signature asset name must be flat: {sig_asset}");
            assert!(!url.contains("pocketui.xyz"), "beta feeds must stay off Vercel: {url}");
            for other in &all[i + 1..] {
                assert_ne!(url, other, "beta feed URLs must be distinct");
            }
        }
        // resolve() works with flat GitHub Releases beta feed URLs for both absolute URLs and relative filenames.
        let abs = "https://github.com/robbyczgw-cla/pocket-ui/releases/download/v0.11.1-beta.1/pocket-ui-0.11.1-beta.1-aarch64.tar.gz";
        assert_eq!(resolve(BETA_URL_STABLE, abs), abs);
        assert_eq!(
            resolve(BETA_URL_STABLE, "pocket-ui-0.11.1-beta.1-aarch64.tar.gz"),
            format!("{BETA_FEED_BASE}/pocket-ui-0.11.1-beta.1-aarch64.tar.gz")
        );
        // Custom overrides never hit public GitHub beta feeds.
        assert_eq!(beta_url_for("file:///tmp/update.json"), None);
        assert_eq!(beta_url_for("https://example.test/updates/update.json"), None);
        assert_eq!(beta_url_for("https://pocketui.xyz/updates/darkos-test/update.json"), None);
    }

    #[test]
    fn parse_manifest_rejects_unknown_format_and_beta_fails_closed() {
        use base64::Engine;
        use ed25519_dalek::{Signer, SigningKey};

        let key = SigningKey::from_bytes(&[17u8; 32]);
        let pub_key = key.verifying_key().to_bytes();
        for bad_format in [0u32, 2, 99] {
            let json = format!(r#"{{"format":{bad_format},"app":null}}"#);
            let sig = base64::engine::general_purpose::STANDARD.encode(key.sign(json.as_bytes()).to_bytes());
            let err = parse_manifest(json.as_bytes(), &sig, &pub_key).unwrap_err();
            assert!(err.starts_with("update list:") && err.contains(&bad_format.to_string()), "{err}");
            assert!(is_integrity_error(&err), "unknown format must fail closed in fetch_channel: {err}");
        }
        let err = fetch_channel(UpdateChannel::Beta, STABLE_URL_ROCKNIX, Some(BETA_URL_STABLE), |u| {
            if u == STABLE_URL_ROCKNIX {
                Ok(manifest_for("0.11.0"))
            } else {
                let json = br#"{"format":99,"app":null}"#;
                let sig = base64::engine::general_purpose::STANDARD.encode(key.sign(json).to_bytes());
                parse_manifest(json, &sig, &pub_key)
            }
        })
        .unwrap_err();
        assert!(err.contains("unsupported format 99"), "{err}");
    }

    #[test]
    fn stable_never_touches_beta_and_beta_picks_newer_or_returns_to_stable() {
        // Stable ignores Beta completely, even when Beta has a newer build or tampered error.
        let mut called = Vec::new();
        let (m, src) = fetch_channel(UpdateChannel::Stable, STABLE_URL_ROCKNIX, Some(BETA_URL_STABLE), |u| {
            called.push(u.to_string());
            if u == STABLE_URL_ROCKNIX { Ok(manifest_for("0.11.0")) } else { Err(NOT_SIGNED.to_string()) }
        })
        .unwrap();
        assert_eq!(called, vec![STABLE_URL_ROCKNIX]);
        assert_eq!(m.app.unwrap().version, "0.11.0");
        assert_eq!(src, STABLE_URL_ROCKNIX);

        // Beta picks newer beta over older stable.
        let mut called = Vec::new();
        let (m, src) = fetch_channel(UpdateChannel::Beta, STABLE_URL_ROCKNIX, Some(BETA_URL_STABLE), |u| -> Result<Manifest, String> {
            called.push(u.to_string());
            if u == STABLE_URL_ROCKNIX { Ok(manifest_for("0.11.0")) } else { Ok(manifest_for("0.12.0-beta.1")) }
        })
        .unwrap();
        assert_eq!(called, vec![STABLE_URL_ROCKNIX, BETA_URL_STABLE]);
        assert_eq!(m.app.unwrap().version, "0.12.0-beta.1");
        assert_eq!(src, BETA_URL_STABLE);

        // Automatic return to Stable once final Stable is newer than Beta RC.
        let (m, src) = fetch_channel(UpdateChannel::Beta, STABLE_URL_ROCKNIX, Some(BETA_URL_STABLE), |u| -> Result<Manifest, String> {
            if u == STABLE_URL_ROCKNIX { Ok(manifest_for("0.12.0")) } else { Ok(manifest_for("0.12.0-rc.2")) }
        })
        .unwrap();
        assert_eq!(m.app.unwrap().version, "0.12.0");
        assert_eq!(src, STABLE_URL_ROCKNIX);

        // Android Beta also automatically returns to Android Stable when final APK releases.
        let (m, src) = fetch_channel(UpdateChannel::Beta, STABLE_URL_ANDROID, Some(BETA_URL_ANDROID), |u| -> Result<Manifest, String> {
            if u == STABLE_URL_ANDROID { Ok(manifest_for("0.12.0-android.1")) } else { Ok(manifest_for("0.12.0-rc.1")) }
        })
        .unwrap();
        assert_eq!(m.app.unwrap().version, "0.12.0-android.1");
        assert_eq!(src, STABLE_URL_ANDROID);

        // Missing beta feed (HTTP 404) falls back cleanly to Stable.
        let (m, src) = fetch_channel(UpdateChannel::Beta, STABLE_URL_ROCKNIX, Some(BETA_URL_STABLE), |u| {
            if u == STABLE_URL_ROCKNIX {
                Ok(manifest_for("0.11.0"))
            } else {
                Err("No updates published yet. A new version installs like the first one; your games and settings stay.".to_string())
            }
        })
        .unwrap();
        assert_eq!(m.app.unwrap().version, "0.11.0");
        assert_eq!(src, STABLE_URL_ROCKNIX);

        // Bad signature on Beta fails closed and never installs or silently hides tampering.
        let err = fetch_channel(UpdateChannel::Beta, STABLE_URL_ROCKNIX, Some(BETA_URL_STABLE), |u| {
            if u == STABLE_URL_ROCKNIX { Ok(manifest_for("0.11.0")) } else { Err(NOT_SIGNED.to_string()) }
        })
        .unwrap_err();
        assert!(err.contains("isn't signed by us"), "{err}");
    }
}
