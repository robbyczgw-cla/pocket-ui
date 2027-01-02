//! Hosts where pocket-ui is the card's only frontend: BaseOS and PaperPlaneOS. They have no ROCKNIX tools and no
//! EmulationStation, pocket-ui writes system.cfg itself, and pocket-fb answers `grim`.
//!
//! Ask here for what follows from that. Facts about BaseOS's own kernel and system stay with `baseos::host`.

/// pocket-ui is this card's only frontend (BaseOS, PaperPlaneOS). False outside the `brick` build.
pub fn here() -> bool {
    #[cfg(feature = "brick")]
    { crate::baseos::host() || crate::paperplane::host() }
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

/// The folder on the card where the player puts a missing emulator by hand: only where no update brings it, as pocket-ui's
/// own Updates page is off (PaperPlaneOS). None: Settings › System › Updates has it.
pub fn cores_by_hand() -> Option<&'static str> {
    #[cfg(feature = "brick")]
    if crate::paperplane::host() { return Some("pocket-ui/app/cores"); }
    None
}

#[cfg(all(test, target_os = "linux", feature = "brick"))]
mod tests {
    use super::*;

    #[test]
    fn what_a_player_can_be_told_to_look_for() {
        crate::paperplane::check_hosts(|h| {
            assert_eq!(without_rocknix(), h != "linux");
            // Never a way to a page that isn't there, and never a folder where an update does it.
            assert_eq!(cores_by_hand().is_some(), crate::device::hides("updates", true, false));
        });
    }

    #[test]
    fn hosts() {
        crate::paperplane::check_hosts(|h| {
            let only = matches!(h, "paperplane" | "baseos");
            let brick = h == "brick-card";
            assert_eq!((here(), here_or_own_brick(), here_or_brick()), (only, only || brick, only || brick));
        });
    }

    #[test]
    fn a_trimui_beside_another_frontend() {
        crate::paperplane::check_hosts_with(|cmd, _| { cmd.env_remove("POCKETUI_BRICK_STANDALONE"); }, |h| {
            let only = matches!(h, "paperplane" | "baseos");
            assert_eq!((here(), here_or_own_brick(), here_or_brick()), (only, only, only || h == "brick-card"));
        });
    }
}
