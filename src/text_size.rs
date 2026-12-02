/// Settings → Look & feel → Text size: the type of every screen as designed, an eighth larger, or a quarter larger
/// (`crate::type_scale`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextSize {
    Normal,
    Medium,
    Large,
}

/// The device's text size when none was chosen (`TextSize::for_device`).
impl Default for TextSize {
    fn default() -> Self {
        // Android has no device table: the design's size, as before.
        #[cfg(target_os = "android")]
        return TextSize::Normal;
        #[cfg(not(target_os = "android"))]
        TextSize::for_device(crate::device::current().model)
    }
}

impl TextSize {
    /// The size a device starts with: Large on the RG Rotate, whose 720x720 panel is small for the 640x480 design
    /// scaled up (Alex, 01.12.2026, on his unit: "everything is too small", Large looks right); Normal everywhere else.
    pub fn for_device(model: Option<crate::device::Model>) -> TextSize {
        if model == Some(crate::device::Model::RgRotate) { TextSize::Large } else { TextSize::Normal }
    }

    pub const ALL: [TextSize; 3] = [TextSize::Normal, TextSize::Medium, TextSize::Large];

    pub fn label(self) -> &'static str {
        match self {
            TextSize::Normal => "Normal",
            TextSize::Medium => "Medium",
            TextSize::Large => "Large",
        }
    }

    /// The next size, Large going round to Normal (A, right, R1 on the first start).
    pub fn next(self) -> TextSize {
        TextSize::ALL[(TextSize::ALL.iter().position(|t| *t == self).unwrap_or(0) + 1) % TextSize::ALL.len()]
    }

    /// The size before, Normal going round to Large (left).
    pub fn previous(self) -> TextSize {
        TextSize::ALL[(TextSize::ALL.iter().position(|t| *t == self).unwrap_or(0) + TextSize::ALL.len() - 1) % TextSize::ALL.len()]
    }
}

#[cfg(test)]
mod tests {
    use super::TextSize;
    use crate::device::Model;

    #[test]
    fn the_rg_rotate_starts_with_large_text_and_every_other_device_with_normal() {
        assert_eq!(TextSize::for_device(Some(Model::RgRotate)), TextSize::Large);
        for m in [None, Some(Model::Rg556), Some(Model::MiniV2), Some(Model::RgDsPlus), Some(Model::PocketClassic)] {
            assert_eq!(TextSize::for_device(m), TextSize::Normal, "{m:?}");
        }
    }
}
