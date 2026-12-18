use std::collections::BTreeMap;

use minicode_protocol::HarnessId;
use minicode_protocol::sessions::RuntimeMode;
use minicode_protocol::settings::{LastUsedModel, ModelDefaults};

pub const HARNESS_ORDER: [HarnessId; 5] = [
    HarnessId::new("claude"),
    HarnessId::new("codex"),
    HarnessId::new("opencode"),
    HarnessId::new("pi"),
    HarnessId::new("antigravity"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewChatChoice {
    pub harness: HarnessId,
    pub model: String,
    pub model_settings: BTreeMap<String, String>,
}

pub fn new_chat_access(defaults: &ModelDefaults, last_used: &LastUsedModel) -> RuntimeMode {
    [defaults.runtime_mode, last_used.runtime_mode]
        .into_iter()
        .flatten()
        .find(|mode| *mode != RuntimeMode::Unknown)
        .unwrap_or(RuntimeMode::Supervised)
}

pub fn reuses_last_used(defaults: &ModelDefaults) -> bool {
    defaults.default_harness.is_none()
        && defaults.runtime_mode.is_none()
        && defaults.default_models.is_empty()
        && defaults.default_model_settings.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_chat_reuse_requires_every_default_source_to_be_empty() {
        let vectors: Vec<serde_json::Value> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../packages/core/src/newChat.reuse-vectors.json"
        )))
        .expect("shared new-chat reuse cases");
        for case in vectors {
            let defaults = serde_json::from_value(case["defaults"].clone()).expect("defaults");
            assert_eq!(
                reuses_last_used(&defaults),
                case["reuse"].as_bool().expect("reuse"),
                "{case}"
            );
        }
    }
}
