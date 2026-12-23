//! Shelf space and the crate (`pocket_ui::shelf_space`, `pocket_ui::crate_scene`) with the feature `shelf-space`; the
//! big shelf's own code. Without it (a build from a tree where the big pocket-ui has not released Shelf space yet): Shelf
//! space is always off, the Settings row and the crate are not there, and nothing of it is compiled.

#[cfg(feature = "shelf-space")]
pub use pocket_ui::shelf_space::{order, Fill, ShelfSpace, CHOICES};

#[cfg(not(feature = "shelf-space"))]
pub use off::*;

#[cfg(not(feature = "shelf-space"))]
mod off {
    use std::path::{Path, PathBuf};

    pub const CHOICES: [u32; 0] = [];

    #[allow(dead_code)]
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Fill {
        Recent,
        Favourites,
        Pick,
    }

    pub fn order(_: Fill, _: &[PathBuf], _: &[PathBuf], _: &[PathBuf]) -> Vec<PathBuf> {
        Vec::new()
    }

    /// Always off: every game on the shelf.
    #[derive(Clone, Debug, Default, PartialEq)]
    pub struct ShelfSpace {
        pub limit: Option<u32>,
        pub shelf: Vec<PathBuf>,
    }

    #[allow(dead_code)]
    impl ShelfSpace {
        pub fn load(_: &Path) -> ShelfSpace {
            ShelfSpace::default()
        }
        pub fn save(&self, _: &Path) {}
        pub fn on(&self) -> bool {
            false
        }
        pub fn on_shelf(&self, _: &Path) -> bool {
            true
        }
        pub fn free(&self) -> u32 {
            0
        }
        pub fn switch_on(&mut self, _: u32, _: impl IntoIterator<Item = PathBuf>) {}
        pub fn switch_off(&mut self) {}
        pub fn swap(&mut self, _: &Path, _: &Path) -> bool {
            false
        }
        pub fn put(&mut self, _: &Path) -> bool {
            false
        }
        pub fn put_away(&mut self, _: &Path) -> bool {
            false
        }
        pub fn forget_missing(&mut self, _: impl Fn(&Path) -> bool) -> bool {
            false
        }
    }
}
