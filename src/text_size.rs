/// Settings → Look & feel → Text size: the type of every screen as designed, or a quarter larger (`crate::type_scale`).
/// Normal is the same size in millimetres on every handheld (`type_scale::density_for`), so every device starts with it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextSize {
    #[default]
    Normal,
    /// A settings.json from before 05.12.2026 may say "medium" (the step between, removed): it reads as Large, the
    /// larger choice, so nobody who asked for larger type gets smaller type.
    #[serde(alias = "medium")]
    Large,
}

impl TextSize {
    pub const ALL: [TextSize; 2] = [TextSize::Normal, TextSize::Large];

    pub fn label(self) -> &'static str {
        match self {
            TextSize::Normal => "Normal",
            TextSize::Large => "Large",
        }
    }

    /// The other size (A, right, R1 on the first start; left too: two sizes).
    pub fn next(self) -> TextSize {
        TextSize::ALL[(TextSize::ALL.iter().position(|t| *t == self).unwrap_or(0) + 1) % TextSize::ALL.len()]
    }

    /// The size before (left): with two sizes, the other one.
    pub fn previous(self) -> TextSize {
        TextSize::ALL[(TextSize::ALL.iter().position(|t| *t == self).unwrap_or(0) + TextSize::ALL.len() - 1) % TextSize::ALL.len()]
    }
}

#[cfg(test)]
mod tests {
    use super::TextSize;

    /// Two sizes, Normal on every handheld (the RG Rotate started with Large until Normal was the
    /// Brick's millimetres there too), and a saved "medium" reads as Large.
    #[test]
    fn every_device_starts_with_normal_and_a_saved_medium_reads_as_large() {
        assert_eq!(TextSize::default(), TextSize::Normal);
        assert_eq!(serde_json::from_str::<TextSize>("\"medium\"").unwrap(), TextSize::Large);
        assert_eq!(serde_json::from_str::<TextSize>("\"large\"").unwrap(), TextSize::Large);
        assert_eq!(serde_json::from_str::<TextSize>("\"normal\"").unwrap(), TextSize::Normal);
        assert_eq!(serde_json::to_string(&TextSize::Large).unwrap(), "\"large\"", "written back as large");
        assert_eq!((TextSize::Normal.next(), TextSize::Large.next(), TextSize::Normal.previous()), (TextSize::Large, TextSize::Normal, TextSize::Large));
    }
}
