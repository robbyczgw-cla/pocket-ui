//! The one caution on "Add your games": a system this handheld runs, though not every game of it runs smoothly.
//! and a system the handheld cannot play at all get nothing (routing is not touched here: hostsys.rs decides who plays).
//!
//! Sources of the table (a general caution, so a solid consensus is enough; no numbers are claimed):
//! - Our own runs: POCKET-BENCH-2026-10-31 (Mini V2: PS2 mixed, fan starts in several games; GameCube/Wii/3DS/Xbox start,
//!   Xbox stutters), ODIN-BENCH-2026-10-31 (Odin 2 Mini: GameCube 7 games, 2 of them short of full speed; PS2 14 games,
//!   about half at full speed or playable, 3 too slow, 2 stopped by the fan), DS-H700-2026-10-31 (H700: melonDS
//!   too slow, DraStic about 80-100 %), docs/MEASURED.md, docs/BIG-EMULATORS.md, docs/DEVICES.md.
//! - Public handheld compatibility lists and reviews, by chip: Snapdragon 865 (Retroid Pocket 5 / Mini family: PS2 and
//!   GameCube playable for many games, heavy ones not; Wii and 3DS mixed; Dreamcast, PSP, N64, DS fine), Snapdragon 8 Gen 2
//!   (Odin 2 family, Pocket 6: PS2, GameCube, Wii, 3DS, Dreamcast, PSP broadly fine; PS3, Wii U, Vita and Xbox for
//!   selected games), Allwinner H700 (RG35XX / RG40XX / RG34XX: up to PlayStation smooth; N64, PSP, Dreamcast, DS and
//!   Saturn only some games, at reduced speed or frameskip), RK3568 (RG DS Plus, reviews: up to PlayStation and DS at full
//!   speed, N64 playable, Dreamcast and PSP only some games).
use crate::device_model::Model;

/// The sentence (one string, translated in assets/i18n).
pub const NOTE: &str = "Runs on this handheld, but not every game runs smoothly.";

/// A chip family of `docs/DEVICES.md`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Family {
    Sd865,
    Sd8Gen2,
    H700,
    /// The RG DS Plus's RK3568 and the RK3566 handhelds (four Cortex-A55): DS full speed on DraStic, N64/PSP/Dreamcast only some games.
    Rk3566,
    /// The RG Rotate's Unisoc T618 (2x Cortex-A75 + 6x Cortex-A55, Mali-G52 MC2): up to Dreamcast, PSP, N64 and DS fine;
    /// Saturn, GameCube, Wii and PS2 only some games. Public T618 lists and RG Rotate reviews (review,
    /// RG Rotate defaults study, 01.12.2026: Saturn 85-90 %, GameCube 60-70 % under Android, PS2 40-50 % under
    /// AetherSX2; beebono's own T618 Dolphin config runs at 0.5x with VISkip), until measured on the device.
    T618,
    /// The RG Vita Pro's Rockchip RK3576 (4x Cortex-A72 + 4x Cortex-A53, Mali-G52 MC3): a faster CPU than the T618 but a
    /// Mali-G52 GPU of the same family, so the same 3D-heavy systems get the note (and 3DS), until measured on the device.
    Rk3576,
}

fn family(model: Model) -> Option<Family> {
    match model {
        Model::MiniV2 | Model::MiniV1 | Model::Pocket5 | Model::Flip2 => Some(Family::Sd865),
        Model::Pocket6 | Model::Nova | Model::Odin2 | Model::Odin2Mini | Model::Odin2Portal => Some(Family::Sd8Gen2),
        // The R36S's Cortex-A35 is slower than the H700's A53: the same systems get the note.
        Model::H700(_) | Model::Rk3326(_) => Some(Family::H700),
        Model::RgDsPlus | Model::Rk3566(_) => Some(Family::Rk3566),
        Model::RgRotate => Some(Family::T618),
        Model::RgVitaPro => Some(Family::Rk3576),
        // The RG556's T820 (4x A76 + 4x A55, render_scale::Class::T820) is not measured: no family yet.
        Model::PocketClassic | Model::Rg556 => None,
        #[cfg(feature = "brick")] Model::Brick(_) => None,
    }
}

/// ROCKNIX system ids with the note, per family.
const TABLE: &[(Family, &[&str])] = &[
    (Family::Sd865, &["ps2", "gamecube", "wii", "3ds", "xbox"]),
    (Family::Sd8Gen2, &["ps2", "gamecube", "xbox", "ps3", "wiiu", "psvita"]),
    (Family::H700, &["n64", "psp", "dreamcast", "nds", "saturn"]),
    (Family::Rk3566, &["n64", "psp", "dreamcast", "saturn"]),
    // No 3DS: no T618 source says how it plays (a table lists it without one).
    (Family::T618, &["saturn", "gamecube", "wii", "ps2"]),
    (Family::Rk3576, &["gamecube", "wii", "ps2", "3ds"]),
];

/// The note for `system` on `model` (None: an unknown handheld, a system without a caution).
pub fn note_for(model: Option<Model>, system: &str) -> Option<&'static str> {
    let fam = family(model?)?;
    TABLE.iter().any(|(f, ids)| *f == fam && ids.contains(&system)).then_some(NOTE)
}

/// `note_for` on this handheld.
pub fn note(system: &str) -> Option<&'static str> {
    note_for(crate::device::current().model, system)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device_model::h700_board;

    fn rg28() -> Option<Model> {
        Some(Model::H700(h700_board("Anbernic RG28XX", &[]).unwrap()))
    }

    fn systems(model: Option<Model>) -> Vec<&'static str> {
        ["psx", "n64", "psp", "dreamcast", "nds", "saturn", "ps2", "gamecube", "wii", "3ds", "xbox", "ps3", "wiiu", "psvita", "gba"]
            .into_iter()
            .filter(|s| note_for(model, s).is_some())
            .collect()
    }

    #[test]
    fn mini_v2_gets_it_on_the_big_emulators() {
        assert_eq!(systems(Some(Model::MiniV2)), ["ps2", "gamecube", "wii", "3ds", "xbox"]);
    }

    #[test]
    fn odin_2_mini_gets_it_where_benches_and_reviews_say_selected_games() {
        assert_eq!(systems(Some(Model::Odin2Mini)), ["ps2", "gamecube", "xbox", "ps3", "wiiu", "psvita"]);
    }

    #[test]
    fn rg28xx_gets_it_on_the_heavier_systems_and_not_on_playstation() {
        assert_eq!(systems(rg28()), ["n64", "psp", "dreamcast", "nds", "saturn"]);
        assert_eq!(note_for(rg28(), "psx"), None);
    }

    #[test]
    fn rg_ds_plus_gets_it_on_the_heavier_systems_but_not_on_ds() {
        assert_eq!(systems(Some(Model::RgDsPlus)), ["n64", "psp", "dreamcast", "saturn"]);
    }

    /// The RG Rotate's T618 (until measured on the device): the heavy systems of its image, not N64, PSP, Dreamcast or DS,
    /// which public T618 lists put at nearly every game.
    #[test]
    fn rg_rotate_gets_it_on_saturn_and_the_big_emulators_only() {
        assert_eq!(systems(Some(Model::RgRotate)), ["saturn", "ps2", "gamecube", "wii"]);
        for sys in ["n64", "psp", "dreamcast", "nds", "psx", "gba"] {
            assert_eq!(note_for(Some(Model::RgRotate), sys), None, "{sys}");
        }
    }

    /// The RG Vita Pro's RK3576: the systems with a big GPU load, not the ones its Cortex-A72 cores carry (N64, PSP,
    /// Dreamcast, Saturn, DS).
    #[test]
    fn rg_vita_pro_gets_it_on_the_big_emulators_only() {
        assert_eq!(systems(Some(Model::RgVitaPro)), ["ps2", "gamecube", "wii", "3ds"]);
        for sys in ["n64", "psp", "dreamcast", "nds", "saturn", "psx", "gba"] {
            assert_eq!(note_for(Some(Model::RgVitaPro), sys), None, "{sys}");
        }
    }

    #[test]
    fn the_deck_and_unknown_handhelds_get_nothing() {
        assert!(systems(None).is_empty());
    }

    #[test]
    fn every_listed_handheld_has_a_family() {
        for m in [Model::MiniV1, Model::Pocket5, Model::Flip2, Model::Pocket6, Model::Nova, Model::Odin2, Model::Odin2Portal, Model::RgDsPlus] {
            assert!(family(m).is_some());
        }
    }
}
