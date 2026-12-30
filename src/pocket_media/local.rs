//! The media folders beside the games, on every card: `Roms/Videos` and `Roms/Music`.

use super::backend::{Fault, Files, Scan, Span};
use super::identity::Kind;
use super::library::{self, Folder, Root};
use crate::fsutil::dirfd::DirFd;
use std::io;
use std::path::{Path, PathBuf};

/// The folders games are on, the main one first.
pub struct Local(pub Vec<PathBuf>);

impl Local {
    pub fn new(es_systems: &Path) -> Local {
        let main = crate::library::all_systems(es_systems).ok().and_then(|c| crate::library::roms_root(&c));
        Local(crate::library::library_roots(&main.unwrap_or_else(|| PathBuf::from("/storage/roms"))))
    }
}

impl Files for Local {
    /// The main card gets the folder when it has none.
    fn list(&self, kind: Kind, chosen: Option<&str>, stop: &dyn Fn() -> bool) -> Result<Scan, Fault> {
        let Some((main, others)) = self.0.split_first() else { return Ok(Scan::NoCard) };
        let mut dirs = Vec::new();
        match library::folder_or_make(main, kind, chosen) {
            Ok(Folder::Here(dir)) => dirs.push(dir),
            Ok(Folder::Two(names)) => return Ok(Scan::Two(names)),
            Ok(Folder::Missing) => {}
            Err(_) if !main.is_dir() => return Ok(Scan::NoCard),
            // A card that can't be written to still shows what is on it.
            Err(e) => eprintln!("pocket media: no folder in {}: {e}", main.display()),
        }
        for other in others {
            if let Ok(Folder::Here(dir)) = library::folder(other, kind, chosen) {
                dirs.push(dir);
            }
        }
        let mut listings = Vec::new();
        for dir in &dirs {
            match library::read(dir, kind, stop) {
                Ok(l) => listings.push(l),
                Err(e) => eprintln!("pocket media: can't read {}: {e}", dir.display()),
            }
        }
        if listings.is_empty() && !dirs.is_empty() {
            return Err(Fault::Unreadable);
        }
        Ok(Scan::Found(listings))
    }

    /// From its folder on, following no link on the way.
    fn open(&self, _: Kind, root: &Root, rel: &str, _: &dyn Fn() -> bool) -> Result<Span, Fault> {
        let file = DirFd::open_root_allow_mount(&root.dir).and_then(|d| d.open_rel_file_read(Path::new(rel))).map_err(fault)?;
        Span::whole(file.0)
    }
}

fn fault(e: io::Error) -> Fault {
    match e.kind() {
        io::ErrorKind::NotFound => Fault::Gone,
        io::ErrorKind::PermissionDenied => Fault::Permission,
        _ => Fault::Unreadable,
    }
}
