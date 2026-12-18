use std::collections::BTreeMap;

use gpui::{Bounds, WindowBounds, point, px, size};
use serde::{Deserialize, Serialize};

use crate::device::DeviceSettings;

pub const KEY: &str = "minicode.windowState";
pub const MAIN: &str = "main";

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub maximized: bool,
    #[serde(default)]
    pub fullscreen: bool,
}

impl From<WindowBounds> for Saved {
    fn from(bounds: WindowBounds) -> Self {
        let inner = bounds.get_bounds();
        Saved {
            x: f32::from(inner.origin.x),
            y: f32::from(inner.origin.y),
            width: f32::from(inner.size.width),
            height: f32::from(inner.size.height),
            maximized: matches!(bounds, WindowBounds::Maximized(_)),
            fullscreen: matches!(bounds, WindowBounds::Fullscreen(_)),
        }
    }
}

impl Saved {
    pub fn bounds(self) -> WindowBounds {
        let inner = Bounds {
            origin: point(px(self.x), px(self.y)),
            size: size(px(self.width), px(self.height)),
        };
        if self.fullscreen {
            WindowBounds::Fullscreen(inner)
        } else if self.maximized {
            WindowBounds::Maximized(inner)
        } else {
            WindowBounds::Windowed(inner)
        }
    }
}

fn read(text: Option<&str>) -> BTreeMap<String, Saved> {
    text.and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_default()
}

pub fn restored(settings: &DeviceSettings, label: &str) -> Option<WindowBounds> {
    read(settings.get(KEY))
        .get(label)
        .filter(|saved| saved.width > 0. && saved.height > 0.)
        .map(|saved| saved.bounds())
}

pub fn stored_with(text: Option<&str>, label: &str, bounds: WindowBounds) -> String {
    let mut all = read(text);
    all.insert(label.to_owned(), Saved::from(bounds));
    serde_json::to_string(&all).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_label_keeps_its_own_bounds_and_maximized_reads_back() {
        let root = tempfile::tempdir().expect("a temporary data root");
        let mut settings = DeviceSettings::load(root.path());
        let main = WindowBounds::Windowed(Bounds {
            origin: point(px(40.), px(60.)),
            size: size(px(1200.), px(800.)),
        });
        let second = WindowBounds::Maximized(Bounds {
            origin: point(px(0.), px(0.)),
            size: size(px(900.), px(700.)),
        });
        settings
            .update(KEY, |text| stored_with(text, MAIN, main))
            .expect("main saved");
        settings
            .update(KEY, |text| stored_with(text, "window-1", second))
            .expect("second saved");
        let reread = DeviceSettings::load(root.path());
        assert_eq!(restored(&reread, MAIN), Some(main));
        assert_eq!(restored(&reread, "window-1"), Some(second));
        assert_eq!(restored(&reread, "window-2"), None);
    }
}
