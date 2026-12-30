//! The signed runtime manifest: `manifest.json` and `manifest.sig` stay beside an installed add-on, and vouch for it at
//! every start.

use super::catalog::{bad, check_signed, read_needs, Invalid, Json, Needs, Package, Rule, Unfit, Version, MAX_PAYLOAD, POCKET_MEDIA};
use crate::pocket_media::ENGINE_FILE;

pub const MANIFEST_SCHEMA: &str = "pocket-ui-addon-runtime/1";
pub const MAX_MANIFEST: u64 = 16 << 10;
pub const MAX_ENGINE: u64 = 24 << 20;

/// Every file of the package besides `manifest.json` and `manifest.sig`, in the manifest's order. The names are known
/// here, so one from the network can never point anywhere else, nor hide another on a card that ignores case.
pub const FILES: [&str; 9] = [
    "LICENCES/FFmpeg-LICENSE.md",
    "LICENCES/LGPL-2.1.txt",
    "LICENCES/pocket-media.txt",
    "LICENCES/selftest-origin.txt",
    "LICENCES/zig-compiler-rt.txt",
    "LICENCES/zlib.txt",
    "SOURCE.txt",
    ENGINE_FILE,
    "selftest.mkv",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileProof {
    pub name: &'static str,
    pub size: u64,
    pub sha256: String,
}

/// A manifest that was signed by us and keeps to every rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    /// The SHA-256 of its raw bytes: the name of this version wherever one is started or blocked.
    pub sha256: String,
    pub id: String,
    pub version: Version,
    pub needs: Needs,
    /// One entry for each of [`FILES`], in that order.
    pub files: Vec<FileProof>,
}

impl Manifest {
    pub fn read(raw: &[u8], sig: &[u8], key: &[u8; 32]) -> Result<Manifest, Invalid> {
        check_signed(raw, MAX_MANIFEST, sig, key)?;
        let doc = Json::read(raw)?;
        if doc.schema() != Some(MANIFEST_SCHEMA) {
            return Err(Invalid::Schema);
        }
        let [_, id, version, abi, min_app, target, hosts, files] =
            doc.fields(["schema", "id", "version", "engine_abi", "min_app", "target", "hosts", "files"])?;
        if id.text()? != POCKET_MEDIA {
            return bad(Rule::AddOn);
        }
        let manifest = Manifest {
            sha256: crate::signed_data::sha256_hex(raw),
            id: POCKET_MEDIA.to_string(),
            version: version.version()?,
            needs: read_needs(abi, min_app, target, hosts)?,
            files: read_files(files)?,
        };
        if manifest.payload() > MAX_PAYLOAD {
            return bad(Rule::Payload);
        }
        if manifest.engine().size > MAX_ENGINE {
            return bad(Rule::Payload);
        }
        Ok(manifest)
    }

    /// The size of all its files together.
    pub fn payload(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    pub fn engine(&self) -> &FileProof {
        self.files.iter().find(|f| f.name == ENGINE_FILE).expect("read_files takes nothing less than FILES")
    }

    /// Whether this is the very manifest the list's `package` names, and both say the same about it.
    pub fn belongs_to(&self, package: &Package) -> Result<(), Invalid> {
        if self.sha256 != package.manifest_sha256 {
            return bad(Rule::Pair);
        }
        if (&self.id, self.version, &self.needs, self.payload()) != (&package.id, package.version, &package.needs, package.payload) {
            return bad(Rule::Pair);
        }
        Ok(())
    }
}

fn read_files(files: &Json) -> Result<Vec<FileProof>, Invalid> {
    let files = files.list()?;
    if files.len() != FILES.len() {
        return bad(Rule::Files);
    }
    files.iter().zip(FILES).map(|(file, expected)| {
        let [name, size, sha256] = file.fields(["name", "size", "sha256"])?;
        if name.text()? != expected {
            return bad(Rule::Files);
        }
        Ok(FileProof { name: expected, size: size.whole(1, MAX_PAYLOAD)?, sha256: sha256.sha256()? })
    }).collect()
}

/// What the signed manifest says about the engine, for the process that is about to load it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineProof {
    pub size: u64,
    pub sha256: String,
    pub abi: u32,
    pub version: Version,
    pub target: String,
}

/// Why no engine may be loaded on the word of this manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoEngine {
    Invalid(Invalid),
    Unfit(Unfit),
}

/// Checks the signed manifest and names the engine it vouches for. Works on the bytes alone and opens nothing, so the
/// process that loads the engine asks for itself instead of trusting the one that started it.
///
/// Signature, target, interface and app version are checked here. The caller compares size and hash with the sealed copy
/// it is going to load. The system it runs on and the blocked versions are the starting process's part.
pub fn engine_from_proof(manifest: &[u8], sig: &[u8], key: &[u8; 32]) -> Result<EngineProof, NoEngine> {
    engine_for_app(manifest, sig, key, crate::update::app_version())
}

fn engine_for_app(manifest: &[u8], sig: &[u8], key: &[u8; 32], app: &str) -> Result<EngineProof, NoEngine> {
    let manifest = Manifest::read(manifest, sig, key).map_err(NoEngine::Invalid)?;
    manifest.needs.check_app(app).map_err(NoEngine::Unfit)?;
    let engine = manifest.engine();
    Ok(EngineProof {
        size: engine.size,
        sha256: engine.sha256.clone(),
        abi: manifest.needs.engine_abi,
        version: manifest.version,
        target: manifest.needs.target.clone(),
    })
}

#[cfg(test)]
#[path = "proof_tests.rs"]
mod tests;
