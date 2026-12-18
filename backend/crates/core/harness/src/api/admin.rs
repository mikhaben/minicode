use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextRunSpec {
    pub timeout: Duration,
    pub threads: bool,
    pub default_model: Option<String>,
    pub borrowable: bool,
    pub model_pick: Option<TextModelPick>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextModelPick {
    pub hints: &'static [&'static str],
    pub native_needs_slash: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateSpec {
    pub npm_package: String,
    pub args: Vec<String>,
}
