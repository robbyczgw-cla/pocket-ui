//! Memory files that can never change again: the engine and its signed manifest on their way to the worker.
//!
//! The hash is always taken from the sealed copy, never from the card. What was checked is then exactly what gets
//! loaded, whatever happens to the file in between.

use sha2::{Digest, Sha256};
use std::ffi::CStr;
use std::fs::File;
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::fs::FileExt;

/// No writing, no shrinking, no growing, and no taking a seal off again.
pub const ALL_SEALS: libc::c_int = libc::F_SEAL_WRITE | libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_SEAL;

const MAX_MANIFEST: usize = 16 << 10;
const MAX_SIGNATURE: usize = 256;
const PROOF_HEAD: usize = 8;

#[derive(Debug)]
pub enum SealError {
    Io(io::Error),
    /// Not exactly as long as the manifest says.
    Size,
    Hash,
    /// A seal is missing.
    Seals,
    /// The manifest or its signature is empty, too long or not packed as [`seal_proof_memfd`] does it.
    Proof,
}

impl From<io::Error> for SealError {
    fn from(e: io::Error) -> SealError {
        SealError::Io(e)
    }
}

/// A memory file with all four seals on it.
#[derive(Debug)]
pub struct SealedMemfd {
    fd: OwnedFd,
}

impl AsFd for SealedMemfd {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}

impl SealedMemfd {
    /// One that another process sealed. What is in it is still to be checked ([`verify_sealed_fd`]).
    pub fn received(fd: OwnedFd) -> Result<SealedMemfd, SealError> {
        if has_all_seals(fd.as_fd()) { Ok(SealedMemfd { fd }) } else { Err(SealError::Seals) }
    }
}

/// An empty memory file that code may be loaded from. Kernels before 6.3 don't know `MFD_EXEC` and allow it anyway.
fn executable_memfd(name: &CStr) -> io::Result<File> {
    const MFD_EXEC: libc::c_uint = 0x10;
    let flags = libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING;
    match memfd(name, flags | MFD_EXEC) {
        Err(e) if e.raw_os_error() == Some(libc::EINVAL) => memfd(name, flags),
        other => other,
    }
}

pub(super) fn memfd(name: &CStr, flags: libc::c_uint) -> io::Result<File> {
    // SAFETY: a plain system call with a valid name; the new descriptor belongs to the File.
    unsafe {
        let fd = libc::memfd_create(name.as_ptr(), flags);
        if fd < 0 { Err(io::Error::last_os_error()) } else { Ok(File::from_raw_fd(fd)) }
    }
}

pub(super) fn add_seals(fd: BorrowedFd, seals: libc::c_int) -> io::Result<()> {
    // SAFETY: fcntl on a borrowed, open descriptor.
    if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_ADD_SEALS, seals) } < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

fn has_all_seals(fd: BorrowedFd) -> bool {
    // SAFETY: as above. A file that can't be sealed at all answers -1, which would have every bit set.
    let seals = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GET_SEALS) };
    seals >= 0 && seals & ALL_SEALS == ALL_SEALS
}

fn seal(file: File) -> Result<SealedMemfd, SealError> {
    let sealed = SealedMemfd { fd: file.into() };
    add_seals(sealed.as_fd(), ALL_SEALS)?;
    if !has_all_seals(sealed.as_fd()) {
        return Err(SealError::Seals);
    }
    Ok(sealed)
}

/// Copies `file` from its start into memory, seals the copy and checks it. A byte more or less than `expected_size` is
/// as wrong as another hash.
pub fn seal_file_to_memfd(file: &File, expected_size: u64, expected_sha256: &str) -> Result<SealedMemfd, SealError> {
    let copy = executable_memfd(c"pocketmedia")?;
    let mut buf = vec![0u8; 64 << 10];
    let mut at = 0u64;
    while at < expected_size {
        let want = buf.len().min(usize::try_from(expected_size - at).unwrap_or(usize::MAX));
        match read_at(file, &mut buf[..want], at)? {
            0 => return Err(SealError::Size),
            n => {
                copy.write_all_at(&buf[..n], at)?;
                at += n as u64;
            }
        }
    }
    if read_at(file, &mut buf[..1], at)? != 0 {
        return Err(SealError::Size);
    }
    let sealed = seal(copy)?;
    verify_sealed_fd(sealed.as_fd(), expected_size, expected_sha256)?;
    Ok(sealed)
}

/// Whether `fd` is a sealed memory file with exactly these contents. The worker asks this itself before it loads anything.
pub fn verify_sealed_fd(fd: BorrowedFd, expected_size: u64, expected_sha256: &str) -> Result<(), SealError> {
    if !has_all_seals(fd) {
        return Err(SealError::Seals);
    }
    let file = File::from(fd.try_clone_to_owned()?);
    if file.metadata()?.len() != expected_size {
        return Err(SealError::Size);
    }
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 64 << 10];
    let mut at = 0u64;
    loop {
        match read_at(&file, &mut buf, at)? {
            0 => break,
            n => {
                hash.update(&buf[..n]);
                at += n as u64;
            }
        }
    }
    let found: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if at != expected_size || found != expected_sha256 {
        return Err(SealError::Hash);
    }
    Ok(())
}

/// The manifest and its signature, raw as they were signed, in one sealed memory file.
pub fn seal_proof_memfd(manifest_raw: &[u8], sig_raw: &[u8]) -> Result<SealedMemfd, SealError> {
    if !proof_sizes_ok(manifest_raw.len(), sig_raw.len()) {
        return Err(SealError::Proof);
    }
    let file = memfd(c"pocketmedia-proof", libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING)?;
    let mut all = Vec::with_capacity(PROOF_HEAD + manifest_raw.len() + sig_raw.len());
    all.extend((manifest_raw.len() as u32).to_le_bytes());
    all.extend((sig_raw.len() as u32).to_le_bytes());
    all.extend(manifest_raw);
    all.extend(sig_raw);
    file.write_all_at(&all, 0)?;
    seal(file)
}

/// The manifest and the signature out of [`seal_proof_memfd`]'s file.
pub fn read_proof(fd: BorrowedFd) -> Result<(Vec<u8>, Vec<u8>), SealError> {
    if !has_all_seals(fd) {
        return Err(SealError::Seals);
    }
    let file = File::from(fd.try_clone_to_owned()?);
    let mut head = [0u8; PROOF_HEAD];
    file.read_exact_at(&mut head, 0).map_err(|_| SealError::Proof)?;
    let size = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]) as usize;
    let (manifest, sig) = (size(0), size(4));
    if !proof_sizes_ok(manifest, sig) || file.metadata()?.len() != (PROOF_HEAD + manifest + sig) as u64 {
        return Err(SealError::Proof);
    }
    let mut all = vec![0u8; manifest + sig];
    file.read_exact_at(&mut all, PROOF_HEAD as u64)?;
    let sig = all.split_off(manifest);
    Ok((all, sig))
}

fn proof_sizes_ok(manifest: usize, sig: usize) -> bool {
    (1..=MAX_MANIFEST).contains(&manifest) && (1..=MAX_SIGNATURE).contains(&sig)
}

fn read_at(file: &File, buf: &mut [u8], at: u64) -> io::Result<usize> {
    loop {
        match file.read_at(buf, at) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            other => return other,
        }
    }
}
