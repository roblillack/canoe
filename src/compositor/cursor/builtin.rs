//! Canoe's own cursor sets, which need no cursor theme installed.

use std::time::Duration;

use super::{win3x, CursorFrame, CursorImage};

/// One of Canoe's own cursor sets. Picked by its theme name, and drawn for
/// any cursor that no theme has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinCursors {
    /// In the style of Windows 3.x.
    Win3x,
}

impl BuiltinCursors {
    const ALL: [Self; 1] = [Self::Win3x];

    /// The set `theme` names, if it is one of Canoe's own.
    pub fn from_theme(theme: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|set| set.theme() == theme)
    }

    /// The cursor theme name that picks this set.
    pub fn theme(self) -> &'static str {
        match self {
            Self::Win3x => "canoe-win3x",
        }
    }

    /// Cursor `name` for a cursor `target` pixels big.
    pub fn image(self, name: &str, target: u32) -> CursorImage {
        match self {
            Self::Win3x => win3x::image(name, target),
        }
    }

    /// Cursor `name` for a cursor `target` pixels big, ready to draw.
    pub(super) fn frame(self, name: &str, target: u32) -> CursorFrame {
        let (pixels, size, hotspot) = self.image(name, target);
        CursorFrame::new(&pixels, size, hotspot, Duration::ZERO)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sets_are_found_by_their_theme_names() {
        for set in BuiltinCursors::ALL {
            assert_eq!(BuiltinCursors::from_theme(set.theme()), Some(set));
        }
        assert_eq!(BuiltinCursors::from_theme("Adwaita"), None);
    }
}
