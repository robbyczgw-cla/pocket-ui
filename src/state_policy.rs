//! Raw-state size exceptions and cores without save states, shared by the Linux and Android players.

/// Pause-menu notice shown for NEC PC-98 (`np2kai`) instead of Save / Load / Save & quit rows.
pub const NP2KAI_NO_STATES: &str = "No save states for PC-98: games keep their own saves";

/// Cores whose save states are never used, with the line the pause menu shows instead (`Core::apply_state_policy`
/// switches them off before the first resume: no slots, no Continue where I quit, no Earlier, no rewind).
/// - FAKE-08: its pinned adapter copies the cart's Lua state into a fixed 1 MiB buffer without knowing its size, and its
///   loader takes lengths from the file for its copies without checking them against either buffer, so a large cart
///   or a damaged file writes outside its memory. PICO-8 carts keep their own saves.
/// - Neko Project II Kai (`np2kai`): PC-98 games keep disk/HDD saves directly; libretro save states are disabled.
pub fn core_no_states(core_id: &str) -> Option<&'static str> {
    match core_id {
        "fake08" => Some("No save states for PICO-8: carts keep their own saves"),
        "np2kai" => Some(NP2KAI_NO_STATES),
        _ => None,
    }
}
/// Only adapters known to bound their reader by the supplied length belong here.
/// PPSSPP's pinned adapter ignores that length, so it never gets a shorter file as it is: it goes through the padding
/// path below instead.
pub fn core_states_vary(core_id: &str) -> bool {
    matches!(core_id, "mgba" | "nestopia" | "dsperate")
}

/// The shortest state that is handed over padded (`Core::pad_short_states`): real states of these cores are tens of MB.
pub const PADDED_STATE_MIN: usize = 1 << 20;

/// Cores whose `retro_serialize_size` is not the exact length of the state they write, so a state saved earlier is
/// shorter than the size asked at the next start. Such a state is handed over padded with zeros to the size now
/// (`Core::pad_short_states`): the core still reads inside the buffer, which a bare shorter file would not guarantee.
/// - Flycast: the size moves while a game runs (53217183 bytes at the start, 36439543 at quit).
/// - PPSSPP: before its renderer is ready (the first frames after the start) the size is a fixed 134217728 bytes and
///   `retro_serialize` refuses; later it is the measured state rounded up to 8 MiB (41943040 for Bomberman). A state
///   written at quit is the later size, the start asks the earlier one (libretro/libretro.cpp, `retro_serialize_size`).
pub fn core_pads_short_states(core_id: &str) -> bool {
    matches!(core_id, "flycast" | "ppsspp")
}

/// Cores that boot, and run, on a thread of their own that a save or a load stops and starts, and that a size query stops
/// until the next of them (`resume_gate`). They are handed a moment only once that thread runs, measured only together
/// with the save or load it is for, never reset in place and never unloaded while the thread may be anywhere
/// (libretro/libretro.cpp of 1.20.4 and 2.0.2).
pub fn core_boots_on_its_own_thread(core_id: &str) -> bool {
    core_id == "ppsspp"
}

#[cfg(test)]
mod tests {
    #[test]
    fn short_states_require_a_length_bounded_adapter() {
        for core in ["mgba", "nestopia", "dsperate"] {
            assert!(super::core_states_vary(core));
        }
        for core in ["ppsspp", "flycast", "mupen64plus_next", "melondsds", "unknown", ""] {
            assert!(!super::core_states_vary(core), "{core}");
        }
    }

    #[test]
    fn cores_with_an_upper_bound_size_get_padded_states_and_the_rest_do_not() {
        for core in ["ppsspp", "flycast"] {
            assert!(super::core_pads_short_states(core), "{core}");
        }
        for core in ["mgba", "nestopia", "mupen64plus_next", "melondsds", "pcsx_rearmed", "unknown", ""] {
            assert!(!super::core_pads_short_states(core), "{core}");
        }
    }

    #[test]
    fn cores_without_save_states_include_fake08_and_np2kai() {
        assert_eq!(super::core_no_states("np2kai"), Some(super::NP2KAI_NO_STATES));
        assert!(super::core_no_states("fake08").is_some());
        for core in ["snes9x", "mgba", "mupen64plus_next", "pcsx_rearmed", "yabasanshiro", ""] {
            assert_eq!(super::core_no_states(core), None, "{core}");
        }
    }
}
