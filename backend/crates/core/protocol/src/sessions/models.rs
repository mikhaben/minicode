use super::*;

/// A model a harness offers, with its settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentModel {
    pub id: String,
    pub harness: HarnessId,
    pub name: String,
    /// The id the harness itself uses, when it differs from `id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_id: Option<String>,
    /// Who serves the model, for harnesses that route to several providers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<ModelProvider>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<ModelSetting>,
    /// Tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelProvider {
    pub id: String,
    pub name: String,
}

/// A setting of a model, such as reasoning effort.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelSetting {
    pub id: String,
    pub label: String,
    pub kind: ModelSettingKind,
    /// The default value.
    pub value: String,
    pub options: Vec<ModelSettingOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ModelSettingKind {
    Select,
    Toggle,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelSettingOption {
    pub value: String,
    pub label: String,
}

/// Every harness's models, and why a harness has none when its discovery failed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostModelCatalog {
    pub models: BTreeMap<HarnessId, Vec<AgentModel>>,
    pub errors: BTreeMap<HarnessId, String>,
}

/// `models.list`: the models of each installed harness `harnesses` names, or of every one when it
/// names none, discovered in the machine's home folder at startup and every fifteen minutes.
/// `projectId` applies file-only model scoping. A failed refresh retains the previous models
/// and reports the error under `errors`; a harness that isn't installed is left out.
/// Fails `not_found` for an unknown project and `bad_request` for a harness this daemon doesn't
/// know.
pub struct ModelsList;

impl Method for ModelsList {
    const NAME: &'static str = "models.list";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = ModelsListParams;
    type Result = HostModelCatalog;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelsListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harnesses: Option<Vec<HarnessId>>,
}

/// Invalidates model lists for the named harnesses. Subscribe before reading `models.list`.
/// The snapshot names every harness changed since startup; events name changes since the
/// subscriber's previous item. Reopening always returns a new snapshot.
pub struct ModelsChangedTopic;

impl Topic for ModelsChangedTopic {
    const NAME: &'static str = "models.changed";
    const KIND: TopicKind = TopicKind::Delta;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = super::super::backend::NoParams;
    type Snapshot = ModelsChanged;
    type Event = ModelsChanged;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelsChanged {
    pub harnesses: Vec<HarnessId>,
}
