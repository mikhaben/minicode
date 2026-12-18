use minicode_display::text::js_round;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::EditorPane;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DockSide {
    Top,
    Bottom,
    Left,
    Right,
}

impl DockSide {
    pub fn is_vertical(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }

    pub fn default_size(self) -> i64 {
        if self.is_vertical() { 220 } else { 360 }
    }

    pub(super) fn parse(value: &Value) -> Option<Self> {
        match value.as_str()? {
            "top" => Some(Self::Top),
            "bottom" => Some(Self::Bottom),
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            _ => None,
        }
    }
}

pub const DOCK_VIEWPORT: (f64, f64) = (1280.0, 800.0);

pub fn clamp_dock_size(side: DockSide, value: f64, viewport: (f64, f64)) -> i64 {
    let (min, span): (f64, f64) = if side.is_vertical() {
        (88.0, viewport.1)
    } else {
        (180.0, viewport.0)
    };
    if !value.is_finite() {
        return side.default_size();
    }
    let max = min.max((span * 0.7).floor());
    js_round(value).clamp(min, max) as i64
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectTerminalDock {
    pub project_path: String,
    pub pane: EditorPane,
    pub side: DockSide,
    pub size: i64,
    pub open: bool,
}
