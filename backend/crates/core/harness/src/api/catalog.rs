use std::path::PathBuf;

use minicode_kernel::{EnvMap, GuardConfig};
use minicode_protocol::sessions::ModelProvider;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogContext {
    pub binary: PathBuf,
    pub env: EnvMap,
    pub cwd: PathBuf,
    pub guard: GuardConfig,
    pub state_dir: PathBuf,
}

pub type ModelCatalog = Vec<ModelInfo>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub provider: Option<ModelProvider>,
    pub hidden: bool,
    pub default: bool,
    pub context_window: Option<u64>,
    pub settings: Vec<ModelSetting>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelSetting {
    pub id: String,
    pub label: String,
    pub kind: SettingKind,
    pub default: String,
    pub options: Vec<SettingChoice>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingKind {
    Select,
    Toggle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingChoice {
    pub value: String,
    pub label: String,
}

impl ModelSetting {
    pub fn select(id: &str, label: &str, default: String, options: Vec<SettingChoice>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            kind: SettingKind::Select,
            default,
            options,
            description: None,
        }
    }
}

impl SettingChoice {
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
        }
    }
}
