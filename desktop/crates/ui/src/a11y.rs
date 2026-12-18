use gpui::{Role, SharedString, StatefulInteractiveElement, Window};
use serde_json::Value;

pub trait Named: StatefulInteractiveElement {
    fn named(self, role: Role, label: impl Into<SharedString>) -> Self {
        self.role(role).aria_label(label)
    }
}

impl<E: StatefulInteractiveElement> Named for E {}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Control {
    pub role: String,
    pub name: String,
}

impl Control {
    pub fn new(role: &str, name: &str) -> Self {
        Self {
            role: role.to_owned(),
            name: name.to_owned(),
        }
    }

    fn of(node: &Value) -> Self {
        Self::new(
            node["aria"]["role"].as_str().unwrap_or_default(),
            node["aria"]["label"].as_str().unwrap_or_default(),
        )
    }
}

pub struct Tree(Value);

#[derive(Debug, Clone, PartialEq)]
pub struct MeasuredControl {
    pub id: String,
    pub control: Control,
    pub bounds: [f64; 4],
    pub clip: [f64; 4],
}

impl MeasuredControl {
    pub fn visible(&self) -> bool {
        let [x, y, width, height] = self.bounds;
        let [left, top, clip_width, clip_height] = self.clip;
        (x + width).min(left + clip_width) > x.max(left)
            && (y + height).min(top + clip_height) > y.max(top)
    }
}

impl Tree {
    pub fn read(window: &Window) -> Option<Self> {
        let json = window.debug_a11y_tree_json()?;
        Some(Self(
            serde_json::from_str(&json).expect("GPUI writes its accessibility tree as JSON"),
        ))
    }

    pub fn controls(&self) -> Vec<Control> {
        let mut controls: Vec<Control> = self.nodes().values().map(Control::of).collect();
        controls.retain(|control| control.role != "Window");
        controls.sort();
        controls
    }

    pub fn focused(&self) -> Option<Control> {
        let key = self.0["gpui_focus"].as_str()?;
        self.nodes().get(key).map(Control::of)
    }

    pub fn focused_id(&self) -> Option<String> {
        let key = self.0["gpui_focus"].as_str()?;
        self.nodes().get(key)?["accesskit_id"]
            .as_str()
            .map(str::to_owned)
    }

    pub fn tab_stop_count(&self) -> usize {
        self.0["frame"]["tab_stop_count"]
            .as_u64()
            .expect("GPUI records the frame's tab stop count") as usize
    }

    pub fn measurements(&self) -> Vec<MeasuredControl> {
        self.nodes()
            .values()
            .filter_map(|node| {
                Some(MeasuredControl {
                    id: node["accesskit_id"].as_str()?.to_owned(),
                    control: Control::of(node),
                    bounds: serde_json::from_value(node["geometry"]["bounds"].clone()).ok()?,
                    clip: serde_json::from_value(node["geometry"]["clip"].clone()).ok()?,
                })
            })
            .collect()
    }

    fn nodes(&self) -> &serde_json::Map<String, Value> {
        self.0["nodes"]
            .as_object()
            .expect("GPUI's accessibility tree lists its nodes")
    }
}
