//! Signed documents for the tests, made with a throwaway key that no app accepts.

use super::catalog::SignedList;
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};

/// The finished engine package's own manifest, and a list that offers it. Both signed with [`key`].
pub const MANIFEST: &[u8] = include_bytes!("../../tests/fixtures/addons/manifest.json");
pub const MANIFEST_SIG: &[u8] = include_bytes!("../../tests/fixtures/addons/manifest.sig");
pub const LIST: &[u8] = include_bytes!("../../tests/fixtures/addons/addons.json");
pub const LIST_SIG: &[u8] = include_bytes!("../../tests/fixtures/addons/addons.json.sig");

fn signer() -> SigningKey {
    SigningKey::from_bytes(&[42; 32])
}

pub fn key() -> [u8; 32] {
    signer().verifying_key().to_bytes()
}

pub fn sign(raw: &[u8]) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD.encode(signer().sign(raw).to_bytes()).into_bytes()
}

pub fn hash(of: &str) -> String {
    crate::signed_data::sha256_hex(of.as_bytes())
}

/// The fixture `raw` after `change`, as bytes.
pub fn changed(raw: &[u8], change: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut doc = serde_json::from_slice(raw).unwrap();
    change(&mut doc);
    serde_json::to_vec(&doc).unwrap()
}

/// A valid signed list with this serial that blocks these versions. `note` makes other bytes of the same content.
pub fn list_of(serial: u64, blocked: &[String], note: &str) -> SignedList {
    let mut raw = changed(LIST, |d| {
        d["serial"] = json!(serial);
        d["revoked"] = json!(blocked);
    });
    raw.extend(note.bytes());
    SignedList::read(&raw, &sign(&raw), &key()).unwrap()
}
