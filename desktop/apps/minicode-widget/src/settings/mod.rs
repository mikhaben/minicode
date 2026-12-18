pub mod store;
pub mod window;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::readings::RingKey;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edge {
    Left,
    Right,
    Top,
}

pub const SIZE_RANGE: (f64, f64) = (0.7, 1.1);
pub const SIZE_STEP: f64 = 0.05;
pub const THRESHOLD_RANGE: (f64, f64) = (0., 100.);
const THRESHOLD_GAP: f64 = 1.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CardLayout {
    Linear,
    Simple,
    DotMatrix,
    Spotlight,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CardTrigger {
    Hover,
    Click,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Scope {
    Primary,
    MostUsed,
    Window(String),
}

const WINDOW_PREFIX: &str = "window:";

impl Scope {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "primary" => Some(Scope::Primary),
            "urgent" => Some(Scope::MostUsed),
            other => other
                .strip_prefix(WINDOW_PREFIX)
                .filter(|id| !id.is_empty())
                .map(|id| Scope::Window(id.to_owned())),
        }
    }

    pub fn raw(&self) -> String {
        match self {
            Scope::Primary => "primary".to_owned(),
            Scope::MostUsed => "urgent".to_owned(),
            Scope::Window(id) => format!("{WINDOW_PREFIX}{id}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ring {
    pub visible: bool,
    pub scope: Scope,
}

impl Default for Ring {
    fn default() -> Self {
        Self {
            visible: true,
            scope: Scope::Primary,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub layout: CardLayout,
    pub warning_at: f64,
    pub critical_at: f64,
    pub card_trigger: CardTrigger,
    pub show_limit_resets: bool,
    pub hide_inactive: bool,
    pub size: f64,
    pub show_in_full_screen: bool,
    pub side: Edge,
    pub display: Option<String>,
    pub order: Vec<RingKey>,
    pub rings: BTreeMap<String, Ring>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            layout: CardLayout::Spotlight,
            warning_at: 50.,
            critical_at: 80.,
            card_trigger: CardTrigger::Hover,
            show_limit_resets: true,
            hide_inactive: false,
            size: 1.,
            show_in_full_screen: false,
            side: Edge::Right,
            display: None,
            order: Vec::new(),
            rings: BTreeMap::new(),
        }
    }
}

impl Settings {
    pub fn ring(&self, key: &RingKey) -> Ring {
        self.rings
            .get(&key.to_string())
            .cloned()
            .unwrap_or_default()
    }

    pub fn set_ring(&mut self, key: &RingKey, ring: Ring) {
        if ring == Ring::default() {
            self.rings.remove(&key.to_string());
        } else {
            self.rings.insert(key.to_string(), ring);
        }
    }

    pub fn in_order(&self, keys: &[RingKey]) -> Vec<RingKey> {
        let placed: Vec<RingKey> = self
            .order
            .iter()
            .filter(|key| keys.contains(key))
            .cloned()
            .collect();
        let rest = keys.iter().filter(|key| !placed.contains(key)).cloned();
        placed.iter().cloned().chain(rest).collect()
    }

    pub fn set_warning(&mut self, value: f64) {
        self.warning_at = value
            .min(self.critical_at - THRESHOLD_GAP)
            .clamp(THRESHOLD_RANGE.0, THRESHOLD_RANGE.1 - THRESHOLD_GAP);
    }

    pub fn set_critical(&mut self, value: f64) {
        self.critical_at = value
            .max(self.warning_at + THRESHOLD_GAP)
            .clamp(THRESHOLD_RANGE.0 + THRESHOLD_GAP, THRESHOLD_RANGE.1);
    }

    pub fn reorder(&mut self, shown: &[RingKey]) {
        let mut order = self.order.clone();
        let missing: Vec<RingKey> = shown
            .iter()
            .filter(|key| !order.contains(key))
            .cloned()
            .collect();
        order.extend(missing);
        let mut next = shown.iter();
        for slot in order.iter_mut().filter(|key| shown.contains(key)) {
            if let Some(key) = next.next() {
                *slot = key.clone();
            }
        }
        self.order = order;
    }
}

pub fn clamp_size(size: f64) -> f64 {
    let stepped = (size / SIZE_STEP).round() * SIZE_STEP;
    stepped.clamp(SIZE_RANGE.0, SIZE_RANGE.1)
}

pub fn clamp_threshold(value: f64) -> f64 {
    value.clamp(THRESHOLD_RANGE.0, THRESHOLD_RANGE.1)
}
