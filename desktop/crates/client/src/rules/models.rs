use std::collections::BTreeMap;

use minicode_protocol::HarnessId;
use minicode_protocol::sessions::{AgentModel, HostModelCatalog, ModelProvider, ModelSetting};
use minicode_protocol::settings::{FallbackModel, FavoriteModel, LastUsedModel};
use serde::{Deserialize, Serialize};

use super::accounts::harness_title_text;
use minicode_kernel::js_trim;

pub const HARNESSES: [&str; 5] = ["claude", "codex", "opencode", "pi", "antigravity"];
pub const PROVIDER_ROUTED_HARNESSES: [&str; 2] = ["opencode", "pi"];
pub const MODEL_SEARCH_FROM: usize = 15;

const PROVIDER_NAMES: [(&str, &str); 21] = [
    ("amazon-bedrock", "Amazon Bedrock"),
    ("cloudflare-ai-gateway", "Cloudflare AI Gateway"),
    ("cloudflare-workers-ai", "Cloudflare Workers AI"),
    ("deepseek", "DeepSeek"),
    ("github-copilot", "GitHub Copilot"),
    ("huggingface", "Hugging Face"),
    ("kimi-coding", "Kimi For Coding"),
    ("minimax", "MiniMax"),
    ("minimax-cn", "MiniMax CN"),
    ("moonshotai", "Moonshot AI"),
    ("moonshotai-cn", "Moonshot AI CN"),
    ("nvidia", "NVIDIA"),
    ("openai", "OpenAI"),
    ("openai-codex", "OpenAI Codex"),
    ("opencode", "OpenCode Zen"),
    ("opencode-go", "OpenCode Go"),
    ("openrouter", "OpenRouter"),
    ("typesafe", "TypeSafe"),
    ("vercel-ai-gateway", "Vercel AI Gateway"),
    ("xai", "xAI"),
    ("zai", "Z.AI"),
];

fn is_routed(harness: &str) -> bool {
    PROVIDER_ROUTED_HARNESSES.contains(&harness)
}

fn title_case_id(id: &str) -> String {
    id.split('-')
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect::<String>()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn model_provider(model: &AgentModel) -> Option<ModelProvider> {
    if let Some(provider) = &model.provider {
        return Some(provider.clone());
    }
    if !is_routed(model.harness.as_str()) {
        return None;
    }
    let native = model.native_id.as_deref()?;
    let (id, _) = native.split_once('/')?;
    if id.is_empty() {
        return None;
    }
    let name = PROVIDER_NAMES
        .iter()
        .find(|(known, _)| *known == id)
        .map_or_else(|| title_case_id(id), |(_, name)| (*name).to_owned());
    Some(ModelProvider {
        id: id.to_owned(),
        name,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ModelPickerTab {
    Favorites(FavoritesTab),
    Harness(HarnessId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FavoritesTab {
    Favorites,
}

impl ModelPickerTab {
    pub const FAVORITES: Self = Self::Favorites(FavoritesTab::Favorites);
}

pub fn picker_harnesses(installed: impl Fn(&str) -> bool, hidden: &[String]) -> Vec<HarnessId> {
    HARNESSES
        .iter()
        .filter(|harness| installed(harness) && !hidden.iter().any(|hidden| hidden == *harness))
        .map(|harness| HarnessId::new(harness))
        .collect()
}

pub fn coerce_picker_tab(tab: &ModelPickerTab, harnesses: &[HarnessId]) -> ModelPickerTab {
    match tab {
        ModelPickerTab::Harness(harness) if harnesses.contains(harness) => tab.clone(),
        _ => ModelPickerTab::FAVORITES,
    }
}

pub struct CurrentModel<'a> {
    pub id: &'a str,
    pub harness: &'a str,
}

pub fn opening_picker_tab(
    current: Option<&CurrentModel<'_>>,
    favorites: &[String],
    harnesses: &[HarnessId],
) -> ModelPickerTab {
    let Some(current) = current else {
        return harnesses
            .first()
            .map_or(ModelPickerTab::FAVORITES, |harness| {
                ModelPickerTab::Harness(*harness)
            });
    };
    if favorites.iter().any(|id| id == current.id) {
        return ModelPickerTab::FAVORITES;
    }
    coerce_picker_tab(
        &ModelPickerTab::Harness(HarnessId::new(current.harness)),
        harnesses,
    )
}

pub fn favorite_picker_models<'a>(
    favorites: &[String],
    find: impl Fn(&str) -> Option<&'a AgentModel>,
    harnesses: &[HarnessId],
) -> Vec<&'a AgentModel> {
    favorites
        .iter()
        .filter_map(|id| find(id).filter(|model| harnesses.contains(&model.harness)))
        .collect()
}

pub fn toggled_favorites(favorites: &[FavoriteModel], model: &AgentModel) -> Vec<FavoriteModel> {
    if favorites.iter().any(|favorite| favorite.model == model.id) {
        favorites
            .iter()
            .filter(|favorite| favorite.model != model.id)
            .cloned()
            .collect()
    } else {
        let mut next = favorites.to_vec();
        next.push(FavoriteModel {
            harness: model.harness,
            model: model.id.clone(),
        });
        next
    }
}

pub fn matches_model_query(model: &AgentModel, query: &str) -> bool {
    let needle = js_trim(query).to_lowercase();
    if needle.is_empty() {
        return true;
    }
    let provider = model_provider(model);
    let (provider_name, provider_id) = provider.as_ref().map_or(("", ""), |provider| {
        (provider.name.as_str(), provider.id.as_str())
    });
    format!(
        "{} {} {provider_name} {provider_id} {}",
        model.name,
        model.id,
        harness_title_text(model.harness.as_str())
    )
    .to_lowercase()
    .contains(&needle)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PickerRow<'a> {
    pub model: &'a AgentModel,
    pub index: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PickerGroup<'a> {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub models: Vec<PickerRow<'a>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PickerList<'a> {
    pub groups: Vec<PickerGroup<'a>>,
    pub rows: Vec<&'a AgentModel>,
}

pub fn picker_list<'a>(
    tab: &ModelPickerTab,
    models: &[&'a AgentModel],
    query: &str,
) -> PickerList<'a> {
    let matches: Vec<&AgentModel> = models
        .iter()
        .copied()
        .filter(|model| matches_model_query(model, query))
        .collect();
    let routed = match tab {
        ModelPickerTab::Harness(harness) if is_routed(harness.as_str()) => Some(harness),
        _ => None,
    };
    let Some(harness) = routed else {
        let groups = if matches.is_empty() {
            Vec::new()
        } else {
            vec![PickerGroup {
                id: String::new(),
                name: None,
                models: matches
                    .iter()
                    .enumerate()
                    .map(|(index, model)| PickerRow { model, index })
                    .collect(),
            }]
        };
        return PickerList {
            groups,
            rows: matches,
        };
    };
    let mut groups: Vec<PickerGroup<'a>> = Vec::new();
    for model in matches {
        let provider = model_provider(model).unwrap_or_else(|| ModelProvider {
            id: String::new(),
            name: harness_title_text(harness.as_str()),
        });
        match groups.iter_mut().find(|group| group.id == provider.id) {
            Some(group) => group.models.push(PickerRow { model, index: 0 }),
            None => groups.push(PickerGroup {
                id: provider.id,
                name: Some(provider.name),
                models: vec![PickerRow { model, index: 0 }],
            }),
        }
    }
    let mut rows = Vec::new();
    for group in &mut groups {
        for row in &mut group.models {
            row.index = rows.len();
            rows.push(row.model);
        }
    }
    PickerList { groups, rows }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelPickerView<'a> {
    pub shown: ModelPickerTab,
    pub searchable: bool,
    pub needle: String,
    pub harnesses: Vec<HarnessId>,
    #[serde(flatten)]
    pub list: PickerList<'a>,
}

pub fn model_picker_view<'a>(
    tab: Option<&ModelPickerTab>,
    query: &str,
    catalog: Option<&'a HostModelCatalog>,
    harnesses: &[HarnessId],
    favorites: &[String],
    current: Option<&CurrentModel<'_>>,
) -> ModelPickerView<'a> {
    let error_of = |harness: &HarnessId| {
        catalog?
            .errors
            .get(harness)
            .map(String::as_str)
            .filter(|error| !error.is_empty())
    };
    let usable: Vec<_> = harnesses
        .iter()
        .copied()
        .filter(|harness| error_of(harness).is_none())
        .collect();
    let active = current.filter(|model| {
        model
            .harness
            .parse::<HarnessId>()
            .ok()
            .and_then(|id| error_of(&id))
            .is_none()
    });
    let shown = match tab {
        None => opening_picker_tab(active, favorites, &usable),
        Some(tab) => coerce_picker_tab(tab, &usable),
    };
    let pool: Vec<&AgentModel> = match &shown {
        ModelPickerTab::Favorites(_) => favorite_picker_models(
            favorites,
            |id| {
                catalog?
                    .models
                    .values()
                    .flatten()
                    .find(|model| model.id == id)
            },
            &usable,
        ),
        ModelPickerTab::Harness(harness) => catalog
            .and_then(|catalog| catalog.models.get(harness))
            .map(|list| list.iter().collect())
            .unwrap_or_default(),
    };
    let searchable = pool.len() >= MODEL_SEARCH_FROM;
    let needle = if searchable {
        js_trim(query).to_owned()
    } else {
        String::new()
    };
    let list = picker_list(&shown, &pool, &needle);
    ModelPickerView {
        shown,
        searchable,
        needle,
        harnesses: usable,
        list,
    }
}

const EFFORT_SETTING_IDS: [&str; 5] = [
    "effort",
    "reasoning",
    "reasoningEffort",
    "thinking",
    "variant",
];

pub fn is_effort_setting_id(id: &str) -> bool {
    EFFORT_SETTING_IDS.contains(&id)
}

pub fn menu_visible_settings(model: &AgentModel) -> Vec<&ModelSetting> {
    model
        .settings
        .iter()
        .filter(|setting| !(model.harness.as_str() == "opencode" && setting.id == "agent"))
        .collect()
}

pub fn offered_setting_value(setting: &ModelSetting, value: Option<&str>) -> bool {
    value.is_some_and(|value| setting.options.iter().any(|option| option.value == value))
}

pub fn project_model_settings(
    settings: &[ModelSetting],
    values: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    settings
        .iter()
        .map(|setting| {
            let held = values.get(&setting.id).map(String::as_str);
            let value = if offered_setting_value(setting, held) {
                held.unwrap_or(&setting.value)
            } else {
                &setting.value
            };
            (setting.id.clone(), value.to_owned())
        })
        .collect()
}

pub const FALLBACK_MODELS_MAX: usize = 5;

fn same(a: &FallbackModel, b: &FallbackModel) -> bool {
    a.harness == b.harness && a.model == b.model
}

pub fn can_add_fallback(list: &[FallbackModel]) -> bool {
    list.len() < FALLBACK_MODELS_MAX
}

pub fn fallback_limit_text(list: &[FallbackModel]) -> Option<String> {
    (!can_add_fallback(list)).then(|| format!("Up to {FALLBACK_MODELS_MAX} fallback models"))
}

pub fn next_fallback_candidate<'a>(
    list: &[FallbackModel],
    candidates: &'a [FallbackModel],
    primary: Option<&FallbackModel>,
) -> Option<&'a FallbackModel> {
    candidates.iter().find(|candidate| {
        !list.iter().any(|entry| same(entry, candidate))
            && !primary.is_some_and(|primary| same(primary, candidate))
    })
}

pub fn add_fallback(list: &[FallbackModel], entry: FallbackModel) -> Vec<FallbackModel> {
    let mut next = list.to_vec();
    if can_add_fallback(list) && !list.iter().any(|existing| same(existing, &entry)) {
        next.push(entry);
    }
    next
}

pub fn replace_fallback(
    list: &[FallbackModel],
    index: usize,
    entry: FallbackModel,
) -> Vec<FallbackModel> {
    if list
        .iter()
        .enumerate()
        .any(|(at, existing)| at != index && same(existing, &entry))
    {
        return list.to_vec();
    }
    list.iter()
        .enumerate()
        .map(|(at, existing)| {
            if at == index {
                entry.clone()
            } else {
                existing.clone()
            }
        })
        .collect()
}

pub fn remove_fallback(list: &[FallbackModel], index: usize) -> Vec<FallbackModel> {
    list.iter()
        .enumerate()
        .filter(|(at, _)| *at != index)
        .map(|(_, entry)| entry.clone())
        .collect()
}

pub fn move_fallback(list: &[FallbackModel], index: usize, delta: isize) -> Vec<FallbackModel> {
    let mut next = list.to_vec();
    let Some(target) = index
        .checked_add_signed(delta)
        .filter(|target| *target < list.len())
    else {
        return next;
    };
    if index >= list.len() {
        return next;
    }
    let moved = next.remove(index);
    next.insert(target, moved);
    next
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FallbackAction {
    Change,
    Up,
    Down,
    Remove,
}

impl FallbackAction {
    pub const ALL: [Self; 4] = [Self::Change, Self::Up, Self::Down, Self::Remove];

    pub fn label(self) -> &'static str {
        match self {
            Self::Change => "Change model",
            Self::Up => "Move up",
            Self::Down => "Move down",
            Self::Remove => "Remove",
        }
    }
}

pub fn fallback_actions(index: usize, length: usize) -> Vec<FallbackAction> {
    FallbackAction::ALL
        .into_iter()
        .filter(|action| {
            !(*action == FallbackAction::Up && index == 0)
                && !(*action == FallbackAction::Down && index + 1 == length)
        })
        .collect()
}

pub fn fallback_action_of(label: Option<&str>) -> Option<FallbackAction> {
    FallbackAction::ALL
        .into_iter()
        .find(|action| Some(action.label()) == label)
}

pub fn apply_fallback_action(
    list: &[FallbackModel],
    index: usize,
    action: FallbackAction,
) -> Vec<FallbackModel> {
    match action {
        FallbackAction::Remove => remove_fallback(list, index),
        FallbackAction::Up => move_fallback(list, index, -1),
        FallbackAction::Down => move_fallback(list, index, 1),
        FallbackAction::Change => list.to_vec(),
    }
}

pub fn picked_fallback(
    harness: HarnessId,
    id: &str,
    previous: Option<&FallbackModel>,
) -> FallbackModel {
    FallbackModel {
        harness,
        model: id.to_owned(),
        model_settings: previous
            .filter(|previous| previous.harness == harness)
            .map(|previous| previous.model_settings.clone())
            .unwrap_or_default(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CatalogPhase {
    Idle,
    Loading,
    Ready,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CatalogPhaseOf {
    pub kind: CatalogPhase,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCatalogState {
    pub kind: CatalogPhase,
    pub providers: BTreeMap<HarnessId, CatalogPhaseOf>,
    pub catalog: HostModelCatalog,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub read_errors: BTreeMap<HarnessId, String>,
}

impl Default for ModelCatalogState {
    fn default() -> Self {
        Self {
            kind: CatalogPhase::Idle,
            providers: HARNESSES
                .iter()
                .map(|harness| {
                    (
                        HarnessId::new(harness),
                        CatalogPhaseOf {
                            kind: CatalogPhase::Idle,
                        },
                    )
                })
                .collect(),
            catalog: HostModelCatalog {
                models: BTreeMap::new(),
                errors: BTreeMap::new(),
            },
            read_errors: BTreeMap::new(),
        }
    }
}

impl ModelCatalogState {
    pub fn phase(&self, harness: &HarnessId) -> CatalogPhase {
        self.providers
            .get(harness)
            .map_or(CatalogPhase::Idle, |phase| phase.kind)
    }

    pub fn publish(
        &self,
        harness: HarnessId,
        kind: CatalogPhase,
        catalog: Option<HostModelCatalog>,
    ) -> Option<Self> {
        self.publish_answer(harness, kind, catalog, None)
    }

    fn publish_answer(
        &self,
        harness: HarnessId,
        kind: CatalogPhase,
        catalog: Option<HostModelCatalog>,
        read_error: Option<&str>,
    ) -> Option<Self> {
        let catalog = catalog.unwrap_or_else(|| self.catalog.clone());
        if self.phase(&harness) == kind
            && catalog == self.catalog
            && self.read_errors.get(&harness).map(String::as_str) == read_error
        {
            return None;
        }
        let mut read_errors = self.read_errors.clone();
        match read_error {
            Some(message) => {
                read_errors.insert(harness, message.to_owned());
            }
            None => {
                read_errors.remove(&harness);
            }
        }
        let mut providers = self.providers.clone();
        providers.insert(harness, CatalogPhaseOf { kind });
        let pending = HARNESSES.iter().any(|id| {
            matches!(
                providers.get(&HarnessId::new(id)).map(|phase| phase.kind),
                None | Some(CatalogPhase::Idle | CatalogPhase::Loading)
            )
        });
        Some(Self {
            kind: if pending {
                CatalogPhase::Loading
            } else {
                CatalogPhase::Ready
            },
            providers,
            catalog,
            read_errors,
        })
    }

    pub fn loading(&self, harness: HarnessId) -> Option<Self> {
        (self.phase(&harness) != CatalogPhase::Ready && !self.catalog.errors.contains_key(&harness))
            .then(|| self.publish(harness, CatalogPhase::Loading, None))
            .flatten()
    }

    pub fn read(&self, harness: HarnessId, result: &HostModelCatalog) -> Option<Self> {
        let mut errors = self.catalog.errors.clone();
        let error = result.errors.get(&harness);
        match error {
            Some(error) => {
                errors.insert(harness, error.clone());
            }
            None => {
                errors.remove(&harness);
            }
        }
        let kept = result
            .models
            .get(&harness)
            .cloned()
            .or_else(|| error.and_then(|_| self.catalog.models.get(&harness).cloned()));
        let mut models = self.catalog.models.clone();
        match kept {
            Some(kept) => {
                models.insert(harness, kept);
            }
            None => {
                models.remove(&harness);
            }
        }
        let kind = if error.is_some() {
            CatalogPhase::Failed
        } else {
            CatalogPhase::Ready
        };
        self.publish(harness, kind, Some(HostModelCatalog { models, errors }))
    }

    pub fn request_failed(&self, harness: HarnessId, message: &str) -> Option<Self> {
        if self.phase(&harness) == CatalogPhase::Ready || self.catalog.errors.contains_key(&harness)
        {
            return None;
        }
        self.failed(harness, message)
    }

    pub fn failed(&self, harness: HarnessId, message: &str) -> Option<Self> {
        let mut catalog = self.catalog.clone();
        catalog.errors.remove(&harness);
        self.publish_answer(harness, CatalogPhase::Failed, Some(catalog), Some(message))
    }

    pub fn settled(&self, harnesses: &[HarnessId]) -> bool {
        harnesses.iter().all(|harness| {
            matches!(
                self.phase(harness),
                CatalogPhase::Ready | CatalogPhase::Failed
            )
        })
    }

    pub fn models(&self, harness: &HarnessId) -> &[AgentModel] {
        self.catalog.models.get(harness).map_or(&[], Vec::as_slice)
    }

    pub fn error(&self, harness: &HarnessId) -> Option<&str> {
        self.catalog.errors.get(harness).map(String::as_str)
    }

    pub fn find(&self, id: &str) -> Option<&AgentModel> {
        self.catalog
            .models
            .values()
            .flatten()
            .find(|model| model.id == id)
    }

    pub fn display_name<'a>(&'a self, id: &'a str) -> &'a str {
        self.find(id)
            .map_or_else(|| model_id_name(id), |model| model.name.as_str())
    }
}

pub fn model_id_name(id: &str) -> &str {
    match id.split_once(':') {
        Some((harness, rest))
            if !harness.is_empty() && harness.chars().all(|c| c.is_ascii_lowercase()) =>
        {
            rest
        }
        _ => id,
    }
}

pub const RECENT_MODEL_LIMIT: usize = 6;

pub fn recent_model_choices(raw: Option<&str>) -> Vec<FavoriteModel> {
    let Some(parsed) = raw.and_then(|raw| serde_json::from_str::<Vec<serde_json::Value>>(raw).ok())
    else {
        return Vec::new();
    };
    let mut choices: Vec<FavoriteModel> = Vec::new();
    for item in parsed {
        let (Some(harness), Some(model)) = (
            item.get("harness").and_then(serde_json::Value::as_str),
            item.get("model").and_then(serde_json::Value::as_str),
        ) else {
            continue;
        };
        if !HARNESSES.contains(&harness)
            || choices
                .iter()
                .any(|choice| choice.harness.as_str() == harness && choice.model == model)
        {
            continue;
        }
        choices.push(FavoriteModel {
            harness: HarnessId::new(harness),
            model: model.to_owned(),
        });
        if choices.len() == RECENT_MODEL_LIMIT {
            break;
        }
    }
    choices
}

pub fn with_recent_choice(choices: &[FavoriteModel], picked: FavoriteModel) -> Vec<FavoriteModel> {
    std::iter::once(picked.clone())
        .chain(choices.iter().filter(|choice| **choice != picked).cloned())
        .take(RECENT_MODEL_LIMIT)
        .collect()
}

pub struct ModelPick<'a> {
    pub harness: HarnessId,
    pub model: Option<&'a str>,
    pub settings: Option<&'a BTreeMap<String, String>>,
    pub fill: bool,
}

pub fn last_model_pick(previous: &LastUsedModel, pick: ModelPick<'_>) -> LastUsedModel {
    let stored = previous
        .settings_by_harness
        .get(&pick.harness)
        .cloned()
        .unwrap_or_default();
    let incoming = pick.settings.cloned().unwrap_or_default();
    let settings = if pick.fill {
        incoming.into_iter().chain(stored).collect()
    } else {
        stored.into_iter().chain(incoming).collect()
    };
    let model = pick.model.map(str::to_owned).or_else(|| {
        (previous.harness == Some(pick.harness))
            .then(|| previous.model.clone())
            .flatten()
    });
    let mut settings_by_harness = previous.settings_by_harness.clone();
    settings_by_harness.insert(pick.harness, settings);
    LastUsedModel {
        harness: Some(pick.harness),
        model,
        settings_by_harness,
        runtime_mode: previous.runtime_mode,
    }
}

pub fn preferred_model_settings(
    last_used: &LastUsedModel,
    model: &AgentModel,
    current: &BTreeMap<String, String>,
    harness_listed: bool,
) -> BTreeMap<String, String> {
    if !harness_listed {
        return current.clone();
    }
    let mut merged = current.clone();
    if let Some(last) = last_used.settings_by_harness.get(&model.harness) {
        merged.extend(last.clone());
    }
    project_model_settings(&model.settings, &merged)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_choices_skip_unknown_harnesses_and_repeats_and_a_pick_moves_to_the_front() {
        let raw = r#"[{"harness":"claude","model":"claude:a"},{"harness":"nope","model":"x"},
            {"harness":"claude","model":"claude:a"},{"harness":"codex","model":"codex:b"},7]"#;
        let choices = recent_model_choices(Some(raw));
        let ids: Vec<&str> = choices.iter().map(|choice| choice.model.as_str()).collect();
        assert_eq!(ids, ["claude:a", "codex:b"]);
        assert!(recent_model_choices(Some("not json")).is_empty());
        let picked = FavoriteModel {
            harness: HarnessId::new("codex"),
            model: "codex:b".into(),
        };
        let moved = with_recent_choice(&choices, picked);
        let ids: Vec<&str> = moved.iter().map(|choice| choice.model.as_str()).collect();
        assert_eq!(ids, ["codex:b", "claude:a"]);
    }

    #[test]
    fn a_pick_records_its_settings_and_fill_keeps_the_stored_ones() {
        let codex = HarnessId::new("codex");
        let stored = BTreeMap::from([("effort".to_owned(), "high".to_owned())]);
        let previous = LastUsedModel {
            harness: Some(codex),
            model: Some("codex:a".into()),
            settings_by_harness: BTreeMap::from([(codex, stored)]),
            runtime_mode: None,
        };
        let incoming = BTreeMap::from([
            ("effort".to_owned(), "low".to_owned()),
            ("fast".to_owned(), "true".to_owned()),
        ]);
        let pick = |fill| ModelPick {
            harness: codex,
            model: None,
            settings: Some(&incoming),
            fill,
        };
        let replaced = last_model_pick(&previous, pick(false));
        assert_eq!(replaced.settings_by_harness[&codex]["effort"], "low");
        assert_eq!(replaced.model.as_deref(), Some("codex:a"));
        let filled = last_model_pick(&previous, pick(true));
        assert_eq!(filled.settings_by_harness[&codex]["effort"], "high");
        assert_eq!(filled.settings_by_harness[&codex]["fast"], "true");
        let other = last_model_pick(
            &previous,
            ModelPick {
                harness: HarnessId::new("claude"),
                model: None,
                settings: None,
                fill: false,
            },
        );
        assert_eq!(other.model, None);
    }

    #[test]
    fn a_picked_model_takes_the_harnesss_last_settings_it_offers() {
        let model: AgentModel = serde_json::from_value(serde_json::json!({
            "id": "codex:gpt", "harness": "codex", "name": "GPT",
            "settings": [{ "id": "effort", "label": "Effort", "kind": "select", "value": "medium",
                "options": [{ "value": "medium", "label": "Medium" }, { "value": "high", "label": "High" }] }]
        }))
        .expect("a model");
        let last = LastUsedModel {
            settings_by_harness: BTreeMap::from([(
                HarnessId::new("codex"),
                BTreeMap::from([("effort".to_owned(), "high".to_owned())]),
            )]),
            ..LastUsedModel::default()
        };
        let current = BTreeMap::from([("stale".to_owned(), "x".to_owned())]);
        let preferred = preferred_model_settings(&last, &model, &current, true);
        assert_eq!(
            preferred,
            BTreeMap::from([("effort".to_owned(), "high".to_owned())])
        );
        assert_eq!(
            preferred_model_settings(&last, &model, &current, false),
            current
        );
    }

    #[test]
    fn a_name_comes_from_the_catalog_and_falls_back_to_the_id_without_its_harness() {
        let claude = HarnessId::new("claude");
        let state = ModelCatalogState::default();
        assert_eq!(state.display_name("claude:opus-5-5"), "opus-5-5");
        let model: AgentModel = serde_json::from_value(serde_json::json!({
            "id": "claude:opus-5-5", "harness": "claude", "name": "Opus 5.5"
        }))
        .expect("a model");
        let read = HostModelCatalog {
            models: BTreeMap::from([(claude, vec![model])]),
            errors: BTreeMap::new(),
        };
        let state = state.read(claude, &read).expect("a change");
        assert_eq!(state.display_name("claude:opus-5-5"), "Opus 5.5");
        assert!(state.settled(&[claude]));
        assert_eq!(model_id_name("openrouter/x:free"), "openrouter/x:free");
        assert_eq!(model_id_name("gpt-5"), "gpt-5");
    }
}
