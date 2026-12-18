use gpui::Hsla;

use crate::tokens::Theme;

const MATCH_TINT: f32 = 0.22;
const CURRENT_TINT: f32 = 0.62;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FindInk {
    pub matched: Hsla,
    pub current: Hsla,
}

impl Theme {
    pub fn find_ink(&self) -> FindInk {
        FindInk {
            matched: self.accent.opacity(MATCH_TINT),
            current: self.accent.opacity(CURRENT_TINT),
        }
    }
}
