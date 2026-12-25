//! Read only the five regular ustar entries, in order. Never extract paths or
//! execute the embedded updater. Hash the entire stream, including padding.
use super::*;
use card::INCOMPLETE as BAD;
use sha2::{Digest, Sha256};

#[derive(serde::Deserialize)]
struct Description {
    kind: String,
    #[serde(flatten)]
    id: Identity,
    manifest_sha256: String,
    rootfs_gz_sha256: String,
    rootfs_gz_size: u64,
    manifest_size: Option<u64>,
}

struct Archive<'a> {
    file: File,
    total: Sha256,
    cancel: Option<&'a Cancel>,
}

fn octal(raw: &[u8]) -> Check<u64> {
    let n = std::str::from_utf8(raw).map_err(|_| BAD)?.trim_end_matches(['\0',' ']);
    u64::from_str_radix(n, 8).map_err(|_| BAD)
}

impl Archive<'_> {
    fn read(&mut self, buf: &mut [u8]) -> Check<()> {
        if self.cancel.is_some_and(Cancel::is_cancelled) { return Err("Download cancelled."); }
        self.file.read_exact(buf).map_err(|_| BAD)?;
        self.total.update(buf);
        Ok(())
    }

    fn header(&mut self, name: &str, max: u64) -> Check<u64> {
        let mut h = [0;512];
        self.read(&mut h)?;
        let sum = octal(&h[148..156])?;
        h[148..156].fill(b' ');
        let size = octal(&h[124..136])?;
        if sum != h.iter().map(|&b| u64::from(b)).sum::<u64>()
            || &h[..name.len()] != name.as_bytes() || h[name.len()..100].iter().any(|&b| b != 0)
            || !matches!(h[156], 0 | b'0') || &h[257..265] != b"ustar\0\x30\x30"
            || h[345..500].iter().any(|&b| b != 0) || !(1..=max).contains(&size) {
            return Err(BAD);
        }
        Ok(size)
    }

    fn zeroes(&mut self, mut count: u64) -> Check<()> {
        let mut block = [0;512];
        while count > 0 {
            let n = count.min(512) as usize;
            self.read(&mut block[..n])?;
            if block[..n].iter().any(|&b| b != 0) { return Err(BAD); }
            count -= n as u64;
        }
        Ok(())
    }

    fn small(&mut self, name: &str, max: u64) -> Check<Vec<u8>> {
        let size = self.header(name, max)?;
        let mut bytes = vec![0;size as usize];
        self.read(&mut bytes)?;
        self.zeroes((512 - size % 512) % 512)?;
        Ok(bytes)
    }
}

pub(super) fn verify(file: File, key: &[u8;32], cancel: Option<&Cancel>) -> Check<Offer> {
    use std::io::Seek;
    let size = file.metadata().map_err(|_| BAD)?.len();
    if size > MAX_SIZE || size % 512 != 0 { return Err(BAD); }
    let mut tar = Archive { file, total: Sha256::new(), cancel };
    let manifest = tar.small("manifest", 4096)?;
    let json = tar.small("pocket-ui-system.json", 16384)?;
    let sig = tar.small("pocket-ui-system.sig", 256)?;
    crate::signed_data::verify_signed(&json, std::str::from_utf8(&sig).map_err(|_| card::NOT_SIGNED)?, key)
        .map_err(|_| card::NOT_SIGNED)?;
    let desc: Description = serde_json::from_slice(&json).map_err(|_| BAD)?;
    let id = desc.id;
    if desc.kind != "pocket-ui-system/1" || !id.valid()
        || desc.manifest_size.is_some_and(|n| n != manifest.len() as u64)
        || crate::signed_data::sha256_hex(&manifest) != desc.manifest_sha256 { return Err(BAD); }
    let text = std::str::from_utf8(&manifest).map_err(|_| BAD)?;
    if text.lines().count() != 8 || text.contains(['\r','\0'])
        || field(text,"format") != Some("baseos-update/1")
        || field(text,"target") != Some(&id.target)
        || field(text,"version") != Some(&id.version)
        || field(text,"build") != Some(&id.build)
        || field(text,"slot-sectors") != Some(&SECTORS.to_string())
        || field(text,"image-size") != Some(&(512 * SECTORS).to_string())
        || field(text,"image-sha256") != Some(&id.image_sha256)
        || field(text,"native-generation") != Some(&id.native_generation) { return Err(BAD); }

    let mut remaining = tar.header("rootfs.img.gz", MAX_SIZE)?;
    if remaining != desc.rootfs_gz_size { return Err(BAD); }
    let mut buf = vec![0; 128 << 10];
    let mut rootfs = Sha256::new();
    while remaining > 0 {
        let n = buf.len().min(remaining as usize);
        tar.read(&mut buf[..n])?;
        rootfs.update(&buf[..n]);
        remaining -= n as u64;
    }
    if format!("{:x}", rootfs.finalize()) != desc.rootfs_gz_sha256 { return Err(BAD); }
    tar.zeroes((512 - desc.rootfs_gz_size % 512) % 512)?;
    tar.small("baseos-update", 1 << 20)?;
    let tail = size.checked_sub(tar.file.stream_position().map_err(|_| BAD)?).ok_or(BAD)?;
    if !(1024..=65536).contains(&tail) { return Err(BAD); }
    tar.zeroes(tail)?;
    let release = Release { version: id.version.clone(), url: String::new(), mirrors: vec![], preferred_sources: vec![],
        size, sha256: format!("{:x}", tar.total.finalize()), notes: String::new() };
    Ok(Offer { id, release, source: None })
}
