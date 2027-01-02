//! `src/addons/catalog.rs` as 1.1.0-beta.1 was built with it, without its tests. Don't change it: this is what players
//! already have, and a list it refuses reaches none of them.
//!
//! The signed add-on list (`addons.json`) and the rules it shares with the runtime manifest (`proof`).
//!
//! The signature is checked over the raw bytes first, then the JSON is read strictly: a key that is there twice, missing
//! or unknown, a fraction or a wrong type refuses the whole document. File names and addresses never come from the network.

use crate::pocket_media::TARGET;
use serde::de::{Deserialize, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use std::collections::BTreeSet;
use std::fmt;

/// The one add-on this app knows.
pub const POCKET_MEDIA: &str = "pocket-media";

/// Keeps the list apart from every other document signed with the same key.
pub const LIST_SCHEMA: &str = "pocket-ui-addons/1";

/// The hosts an add-on can be released for, in the order both documents name them.
pub const HOSTS: [&str; 3] = ["baseos", "brick", "rocknix"];

pub const MAX_LIST: u64 = 64 << 10;
/// A signature is 88 letters. A bigger file is refused before anything looks at it.
pub const MAX_SIG: u64 = 256;
pub const MAX_PACKAGE: u64 = 16 << 20;
pub const MAX_PAYLOAD: u64 = 48 << 20;
pub const MAX_SOURCE: u64 = 64 << 20;
/// 64 hashes are 4.3 KB, so the blocked versions always fit into one slot of the add-on state.
pub const MAX_REVOKED: usize = 64;
/// The biggest whole number every JSON reader keeps exactly.
pub const MAX_SERIAL: u64 = (1 << 53) - 1;

/// The first app with add-ons.
const FIRST_APP: Version = Version(1, 1, 0);

/// Why a signed document doesn't count.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Invalid {
    /// Bigger than allowed, or empty.
    Size,
    /// Not signed by us, or list and signature are not from the same release.
    Signature,
    /// Signed by us, but another kind of document.
    Schema,
    /// Signed by us, but against the rules.
    Content(Rule),
}

/// The rule a signed document breaks, for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    /// Not JSON as we write it: a fraction, a key that is there twice, something after the end.
    Json,
    /// A field is missing, or one is there that we don't know.
    Fields,
    /// A field holds another kind of value, or one outside its limits.
    Value,
    /// Something is listed twice.
    Twice,
    /// Nothing is listed where something has to be.
    Empty,
    /// More versions are blocked than one slot can keep.
    TooManyBlocked,
    /// It offers a version it blocks itself.
    OffersBlocked,
    /// It asks for an app from before there were add-ons.
    MinApp,
    Target,
    Hosts,
    AddOn,
    /// Not exactly the files we know, in their order.
    Files,
    /// Too big once it is unpacked.
    Payload,
    /// Not the manifest the list names, or the two say different things.
    Pair,
    /// Serial and hash of the saved state don't fit together.
    State,
}

pub(super) fn bad<T>(rule: Rule) -> Result<T, Invalid> {
    Err(Invalid::Content(rule))
}

/// Why a valid add-on is not for this app or this handheld.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unfit {
    /// It needs a newer pocket-ui.
    App,
    /// It speaks another engine interface.
    Engine,
    /// It is built for another kind of system.
    Target,
    /// It is not released for this handheld's system.
    Host,
}

/// A plain `1.2.3`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32);

impl Version {
    /// Exactly three numbers of up to five digits, without leading zeros or anything after them.
    pub fn parse(text: &str) -> Option<Version> {
        let mut parts = text.split('.').map(|p| {
            let plain = (1..=5).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()) && (p == "0" || !p.starts_with('0'));
            plain.then(|| p.parse().ok()).flatten()
        });
        let version = Version(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(version)
    }

    /// The release an app version belongs to: `1.1.0` for "1.1.0", "1.1.0-beta.1" and "1.1.0-rc.1".
    pub fn of_app(text: &str) -> Option<Version> {
        Version::parse(text.split(['-', '+']).next()?)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// Whether the app version `app` may use an add-on that asks for at least `min_app`.
///
/// Only the three numbers count. By the usual order a test build "1.1.0-beta.1" comes before "1.1.0", but it already has
/// everything the add-on needs from 1.1.0, and the signed documents only name plain versions. An app version that can't
/// be read is refused.
pub fn app_is_new_enough(app: &str, min_app: Version) -> bool {
    Version::of_app(app).is_some_and(|app| app >= min_app)
}

/// What an add-on works with: the part the list and the manifest both state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Needs {
    pub engine_abi: u32,
    pub min_app: Version,
    pub target: String,
    pub hosts: Vec<String>,
}

impl Needs {
    /// Whether the app version `app` can load it: asked before an install and again before every start.
    pub fn check_app(&self, app: &str) -> Result<(), Unfit> {
        if self.target != TARGET {
            return Err(Unfit::Target);
        }
        if !app_is_new_enough(app, self.min_app) {
            return Err(Unfit::App);
        }
        if self.engine_abi != crate::pocket_media::ENGINE_ABI {
            return Err(Unfit::Engine);
        }
        Ok(())
    }

    /// [`Needs::check_app`], and released for the system `host` too (one of [`HOSTS`]).
    pub fn check(&self, app: &str, host: &str) -> Result<(), Unfit> {
        self.check_app(app)?;
        if self.hosts.iter().any(|h| h == host) { Ok(()) } else { Err(Unfit::Host) }
    }
}

/// One download of an add-on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    pub id: String,
    pub version: Version,
    pub needs: Needs,
    pub size: u64,
    pub sha256: String,
    /// The size of all its files together, unpacked.
    pub payload: u64,
    /// The full hash of its `manifest.json`: the name of this version wherever one is started or blocked.
    pub manifest_sha256: String,
    pub source_size: u64,
    pub source_sha256: String,
}

const RELEASES: &str = "https://github.com/robbyczgw-cla/pocket-ui/releases/download";

/// The list's file name in the channel and on a card. Its signature has `.sig` after it.
pub const LIST_FILE: &str = "addons.json";

/// Where this app gets the list from. Only the version it was built as decides, never the setting for app updates.
pub fn list_url() -> String {
    list_url_for(crate::update::app_version())
}

/// A test build (`1.1.0-beta.1`) reads the channel for test builds, a release the other one. What follows a `+` only names the build.
pub(super) fn list_url_for(app: &str) -> String {
    let version = app.split_once('+').map_or(app, |(version, _)| version);
    let channel = if version.contains('-') { "addons-channel-beta" } else { "addons-channel" };
    format!("{RELEASES}/{channel}/{LIST_FILE}")
}

impl Package {
    /// Its file name, in the release and on a card.
    pub fn file_name(&self) -> String {
        format!("{}-{}-{}.tar.gz", self.id, self.version, self.needs.target)
    }

    /// Its address, put together from what the app knows and what it has checked.
    pub fn url(&self) -> String {
        format!("{RELEASES}/addon-{}-{}/{}", self.id, self.version, self.file_name())
    }
}

/// A list that was signed by us and keeps to every rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct List {
    pub serial: u64,
    /// The SHA-256 of its raw bytes.
    pub sha256: String,
    /// The manifests of blocked versions.
    pub revoked: BTreeSet<String>,
    pub packages: Vec<Package>,
}

/// A checked list with the bytes it was checked from, to be kept on the card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedList {
    pub list: List,
    pub raw: Vec<u8>,
    pub sig: Vec<u8>,
}

impl SignedList {
    pub fn read(raw: &[u8], sig: &[u8], key: &[u8; 32]) -> Result<SignedList, Invalid> {
        check_signed(raw, MAX_LIST, sig, key)?;
        Ok(SignedList { list: read_list(raw)?, raw: raw.to_vec(), sig: sig.to_vec() })
    }
}

/// The sizes first, then the signature over the raw bytes: nothing else reads a document before this.
pub(super) fn check_signed(raw: &[u8], max: u64, sig: &[u8], key: &[u8; 32]) -> Result<(), Invalid> {
    if raw.is_empty() || raw.len() as u64 > max || sig.is_empty() || sig.len() as u64 > MAX_SIG {
        return Err(Invalid::Size);
    }
    let sig = std::str::from_utf8(sig).map_err(|_| Invalid::Signature)?;
    crate::signed_data::verify_signed(raw, sig, key).map_err(|_| Invalid::Signature)
}

fn read_list(raw: &[u8]) -> Result<List, Invalid> {
    let doc = Json::read(raw)?;
    if doc.schema() != Some(LIST_SCHEMA) {
        return Err(Invalid::Schema);
    }
    let [_, serial, revoked, addons] = doc.fields(["schema", "serial", "revoked", "addons"])?;
    let serial = serial.whole(1, MAX_SERIAL)?;
    let revoked = read_revoked(revoked)?;
    let addons = addons.list()?;
    if addons.is_empty() {
        return bad(Rule::Empty);
    }
    let (mut ids, mut packages) = (BTreeSet::new(), Vec::new());
    for addon in addons {
        // The id alone decides whether the rest is for us: a later app's add-on may be described in other words.
        let id = addon.get("id").ok_or(Invalid::Content(Rule::Fields))?.text()?;
        if !ids.insert(id) {
            return bad(Rule::Twice);
        }
        if id == POCKET_MEDIA {
            read_addon(addon, id, &mut packages)?;
        }
    }
    if packages.iter().any(|p| revoked.contains(&p.manifest_sha256)) {
        return bad(Rule::OffersBlocked);
    }
    Ok(List { serial, sha256: crate::signed_data::sha256_hex(raw), revoked, packages })
}

/// The blocked versions, as the list and the saved state both write them.
fn read_revoked(value: &Json) -> Result<BTreeSet<String>, Invalid> {
    let entries = value.list()?;
    if entries.len() > MAX_REVOKED {
        return bad(Rule::TooManyBlocked);
    }
    let mut revoked = BTreeSet::new();
    for hash in entries {
        if !revoked.insert(hash.sha256()?) {
            return bad(Rule::Twice);
        }
    }
    Ok(revoked)
}

fn read_addon(addon: &Json, id: &str, packages: &mut Vec<Package>) -> Result<(), Invalid> {
    let [_, version, min_app, abi, offers] = addon.fields(["id", "version", "min_app", "engine_abi", "packages"])?;
    let version = version.version()?;
    let offers = offers.list()?;
    if offers.is_empty() {
        return bad(Rule::Empty);
    }
    for offer in offers {
        let [target, hosts, size, sha256, payload, manifest_sha256, source_size, source_sha256] =
            offer.fields(["target", "hosts", "size", "sha256", "payload", "manifest_sha256", "source_size", "source_sha256"])?;
        let needs = read_needs(abi, min_app, target, hosts)?;
        if packages.iter().any(|p| p.id == id && p.needs.target == needs.target) {
            return bad(Rule::Twice);
        }
        packages.push(Package {
            id: id.to_string(),
            version,
            needs,
            size: size.whole(1, MAX_PACKAGE)?,
            sha256: sha256.sha256()?,
            payload: payload.whole(1, MAX_PAYLOAD)?,
            manifest_sha256: manifest_sha256.sha256()?,
            source_size: source_size.whole(1, MAX_SOURCE)?,
            source_sha256: source_sha256.sha256()?,
        });
    }
    Ok(())
}

/// The fields the list and the manifest share, read by the same rules.
pub(super) fn read_needs(abi: &Json, min_app: &Json, target: &Json, hosts: &Json) -> Result<Needs, Invalid> {
    // Another interface is no broken document: a list for newer apps still has to tell this one what is blocked.
    let engine_abi = abi.whole(1, 0xffff)? as u32;
    let min_app = min_app.version()?;
    if min_app < FIRST_APP {
        return bad(Rule::MinApp);
    }
    let target = target.text()?;
    if target != TARGET {
        return bad(Rule::Target);
    }
    let hosts = hosts.list()?.iter().map(|h| h.text().map(str::to_string)).collect::<Result<Vec<_>, _>>()?;
    let in_order: Vec<&str> = HOSTS.into_iter().filter(|h| hosts.iter().any(|x| x == h)).collect();
    if hosts.is_empty() || hosts != in_order {
        return bad(Rule::Hosts);
    }
    Ok(Needs { engine_abi, min_app, target: target.to_string(), hosts })
}

/// JSON as our signed documents may use it: whole numbers only, and no key twice in one object.
/// (`serde_json::Value` quietly keeps the last of two equal keys.)
#[derive(Debug, PartialEq)]
pub(super) enum Json {
    Bool,
    Null,
    Whole(u64),
    Text(String),
    List(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    pub(super) fn read(raw: &[u8]) -> Result<Json, Invalid> {
        serde_json::from_slice(raw).map_err(|_| Invalid::Content(Rule::Json))
    }

    pub(super) fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub(super) fn schema(&self) -> Option<&str> {
        self.get("schema").and_then(|s| s.text().ok())
    }

    /// The values of exactly these keys, in this order.
    pub(super) fn fields<const N: usize>(&self, keys: [&str; N]) -> Result<[&Json; N], Invalid> {
        let Json::Object(fields) = self else { return bad(Rule::Value) };
        if fields.iter().any(|(k, _)| !keys.contains(&k.as_str())) {
            return bad(Rule::Fields);
        }
        let mut out = [self; N];
        for (slot, key) in out.iter_mut().zip(keys) {
            *slot = self.get(key).ok_or(Invalid::Content(Rule::Fields))?;
        }
        Ok(out)
    }

    pub(super) fn list(&self) -> Result<&[Json], Invalid> {
        if let Json::List(items) = self { Ok(items) } else { bad(Rule::Value) }
    }

    pub(super) fn text(&self) -> Result<&str, Invalid> {
        if let Json::Text(text) = self { Ok(text) } else { bad(Rule::Value) }
    }

    pub(super) fn whole(&self, low: u64, high: u64) -> Result<u64, Invalid> {
        match self {
            Json::Whole(n) if (low..=high).contains(n) => Ok(*n),
            _ => bad(Rule::Value),
        }
    }

    pub(super) fn sha256(&self) -> Result<String, Invalid> {
        let text = self.text()?;
        if is_sha256(text) { Ok(text.to_string()) } else { bad(Rule::Value) }
    }

    pub(super) fn version(&self) -> Result<Version, Invalid> {
        Version::parse(self.text()?).ok_or(Invalid::Content(Rule::Value))
    }

    pub(super) fn revoked(&self) -> Result<BTreeSet<String>, Invalid> {
        read_revoked(self)
    }
}

/// 64 small hex letters.
pub(super) fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl<'de> Deserialize<'de> for Json {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Json, D::Error> {
        struct Reader;
        impl<'de> Visitor<'de> for Reader {
            type Value = Json;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("json")
            }
            fn visit_bool<E: Error>(self, _: bool) -> Result<Json, E> {
                Ok(Json::Bool)
            }
            fn visit_unit<E: Error>(self) -> Result<Json, E> {
                Ok(Json::Null)
            }
            fn visit_u64<E: Error>(self, n: u64) -> Result<Json, E> {
                Ok(Json::Whole(n))
            }
            fn visit_str<E: Error>(self, text: &str) -> Result<Json, E> {
                Ok(Json::Text(text.to_string()))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Json, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Json::List(items))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Json, A::Error> {
                let mut fields: Vec<(String, Json)> = Vec::new();
                let mut seen = BTreeSet::new();
                while let Some(key) = map.next_key::<String>()? {
                    if !seen.insert(key.clone()) {
                        return Err(A::Error::custom("twice"));
                    }
                    fields.push((key, map.next_value()?));
                }
                Ok(Json::Object(fields))
            }
        }
        from.deserialize_any(Reader)
    }
}
