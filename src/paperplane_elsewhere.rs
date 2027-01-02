//! [`crate::paperplane`] in the builds that never run on PaperPlaneOS: ROCKNIX's and Android's.

pub const fn host() -> bool {
    false
}

#[path = "paperplane/services.rs"]
pub mod services;
