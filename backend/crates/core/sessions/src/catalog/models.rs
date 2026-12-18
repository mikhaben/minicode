use minicode_harness::api::{ModelInfo, SettingKind};
use minicode_protocol::HarnessId;
use minicode_protocol::sessions::{AgentModel, ModelSetting, ModelSettingKind, ModelSettingOption};

use super::Discovered;

pub(crate) fn agent_models(
    id: HarnessId,
    native_prefix: Option<&str>,
    models: Vec<ModelInfo>,
) -> Discovered {
    let mut discovered = Discovered::default();
    for model in models {
        let hidden = model.hidden;
        let default = model.default;
        let model = {
            let slug = native_prefix
                .and_then(|prefix| model.id.strip_prefix(prefix))
                .unwrap_or(&model.id);
            AgentModel {
                id: format!("{}:{slug}", id.as_str()),
                harness: id,
                name: model.name,
                native_id: Some(model.id.clone()),
                provider: model.provider,
                settings: model
                    .settings
                    .into_iter()
                    .map(|setting| ModelSetting {
                        id: setting.id,
                        label: setting.label,
                        kind: match setting.kind {
                            SettingKind::Select => ModelSettingKind::Select,
                            SettingKind::Toggle => ModelSettingKind::Toggle,
                        },
                        value: setting.default,
                        options: setting
                            .options
                            .into_iter()
                            .map(|choice| ModelSettingOption {
                                value: choice.value,
                                label: choice.label,
                            })
                            .collect(),
                        description: setting.description,
                    })
                    .collect(),
                context_window: model.context_window,
            }
        };
        if !hidden {
            discovered.listed.push(model.clone());
        }
        if default {
            discovered.default = Some(model.id.clone());
        }
        discovered.models.push(model);
    }
    discovered
}
