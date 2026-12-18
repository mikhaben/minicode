use std::collections::BTreeMap;
use std::sync::OnceLock;

use gpui::{Hsla, Rgba};

pub fn provider_tint(harness: &str) -> Hsla {
    static TINTS: OnceLock<BTreeMap<String, [u8; 3]>> = OnceLock::new();
    let tints = TINTS.get_or_init(|| {
        serde_json::from_str(include_str!(
            "../../../../packages/theme/src/providerTints.json"
        ))
        .expect("shared provider tints")
    });
    let [r, g, b] = tints.get(harness).expect("known provider tint");
    Rgba {
        r: f32::from(*r) / 255.,
        g: f32::from(*g) / 255.,
        b: f32::from(*b) / 255.,
        a: 1.,
    }
    .into()
}
