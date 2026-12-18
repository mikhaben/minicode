use serde::{Deserialize, Serialize};

pub const RAIL_FOLDED: f32 = 56. + 2. * 8.;
pub const RAIL_MIN: f32 = 200.;
pub const RAIL_MAX: f32 = 340.;
pub const RAIL_RESET: f32 = 248.;
pub const RAIL_STEP: f32 = 40.;
pub const NARROW_WINDOW: f32 = 900.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RailState {
    #[default]
    Folded,
    Open,
}

impl RailState {
    pub fn toggled(folded: bool) -> RailState {
        if folded {
            RailState::Open
        } else {
            RailState::Folded
        }
    }
}

pub fn rail_folded(viewport: f32, state: RailState) -> bool {
    viewport < NARROW_WINDOW || state == RailState::Folded
}

pub fn rail_width(width: f32) -> f32 {
    if width.is_finite() {
        width.clamp(RAIL_MIN, RAIL_MAX).round()
    } else {
        RAIL_RESET
    }
}
