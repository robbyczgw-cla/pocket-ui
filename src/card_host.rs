//! Hosts where pocket-ui is the card's only frontend: BaseOS. It has no ROCKNIX tools and no
//! EmulationStation, pocket-ui writes system.cfg itself, and pocket-fb answers `grim`.
//!
//! Ask here for what follows from that. Facts about BaseOS's own kernel and system stay with `baseos::host`.

/// pocket-ui is this card's only frontend (BaseOS). False outside the `brick` build.
pub fn here() -> bool {
    #[cfg(feature = "brick")]
    { crate::baseos::host() }
    #[cfg(not(feature = "brick"))]
    { false }
}

/// [`here`], or a TrimUI running from pocket-ui's own card.
pub fn here_or_own_brick() -> bool {
    #[cfg(feature = "brick")]
    { here() || (crate::device::brick() && crate::brick_profile::standalone()) }
    #[cfg(not(feature = "brick"))]
    { false }
}

/// [`here`], or any TrimUI, also one whose card belongs to another frontend.
pub fn here_or_brick() -> bool {
    #[cfg(feature = "brick")]
    { here() || crate::device::brick() }
    #[cfg(not(feature = "brick"))]
    { false }
}

/// No ROCKNIX under pocket-ui: [`here_or_brick`], dArkOS, Android. Its settings and its RetroArch are then no help to name.
pub fn without_rocknix() -> bool {
    #[cfg(feature = "brick")]
    if here_or_brick() || crate::darkos::host() { return true; }
    crate::device::android_profile()
}

#[cfg(all(test, target_os = "linux", feature = "brick"))]
mod tests {
    use super::*;

    #[test]
    fn what_a_player_can_be_told_to_look_for() {
        crate::hosts::check_hosts(|h| {
            assert_eq!(without_rocknix(), h != "linux");
        });
    }

    #[test]
    fn hosts() {
        crate::hosts::check_hosts(|h| {
            let only = h == "baseos";
            let brick = h == "brick-card";
            assert_eq!((here(), here_or_own_brick(), here_or_brick()), (only, only || brick, only || brick));
        });
    }

    #[test]
    fn a_trimui_beside_another_frontend() {
        crate::hosts::check_hosts_with(|cmd, _| { cmd.env_remove("POCKETUI_BRICK_STANDALONE"); }, |h| {
            let only = h == "baseos";
            assert_eq!((here(), here_or_own_brick(), here_or_brick()), (only, only, only || h == "brick-card"));
        });
    }
}
