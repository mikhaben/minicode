use std::collections::BTreeMap;
use std::sync::Arc;

use minicode_protocol::HarnessId;
use minicode_protocol::sessions::{AgentModel, Block, HostModelCatalog, RuntimeMode, TurnState};
use minicode_protocol::settings::{FallbackModel, FavoriteModel, LastUsedModel, ModelDefaults};
use serde::{Deserialize, Serialize};

use super::models::{ModelCatalogState, can_add_fallback, project_model_settings, remove_fallback};
use super::new_chat::{HARNESS_ORDER, new_chat_access};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preference {
    pub harness: HarnessId,
    pub model: Option<String>,
    #[serde(default)]
    pub model_settings: BTreeMap<String, String>,
    pub runtime_mode: Option<RuntimeMode>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Selection {
    Draft {
        preferred: Option<Preference>,
        #[serde(default)]
        recent: Vec<Preference>,
        #[serde(rename = "defaultRuntimeMode")]
        default_runtime_mode: Option<RuntimeMode>,
    },
    Bound {
        harness: HarnessId,
    },
    Pick {
        preference: Preference,
        access: RuntimeMode,
    },
    #[default]
    Offers,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Input {
    pub catalog: HostModelCatalog,
    pub pending: Vec<HarnessId>,
    pub read_errors: BTreeMap<HarnessId, String>,
    pub hidden: Vec<HarnessId>,
    pub connection: Option<String>,
    pub auth_required: Vec<HarnessId>,
    pub sign_in: Vec<HarnessId>,
    pub default_ids: BTreeMap<HarnessId, String>,
    pub selection: Selection,
    pub favorites: Vec<FavoriteModel>,
    pub recents: Vec<FavoriteModel>,
    pub fallbacks: Vec<FallbackModel>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Failure {
    pub harness: HarnessId,
    pub message: String,
    pub action: Action,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    SignIn,
    Retry,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveModel {
    pub harness: HarnessId,
    pub model: String,
    pub model_settings: BTreeMap<String, String>,
    pub runtime_mode: RuntimeMode,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    Preferred,
    Recent,
    Default,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Decision {
    Waiting,
    Offers,
    Bound,
    ReadFailed {
        message: String,
    },
    Empty {
        failures: Vec<Failure>,
    },
    Blocked {
        failure: Failure,
    },
    Chosen {
        source: Source,
        effective: EffectiveModel,
    },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VisibleFallback {
    pub raw_index: usize,
    pub entry: FallbackModel,
}

#[derive(Debug, Serialize)]
pub struct Availability {
    pub selection: Decision,
    pub models: BTreeMap<HarnessId, Vec<AgentModel>>,
    pub favorites: Vec<FavoriteModel>,
    pub recents: Vec<FavoriteModel>,
    pub fallbacks: Vec<VisibleFallback>,
}

impl Input {
    pub fn from_state(state: &ModelCatalogState, selection: Selection) -> Self {
        Self {
            catalog: state.catalog.clone(),
            pending: HARNESS_ORDER
                .into_iter()
                .filter(|harness| !state.settled(&[*harness]))
                .collect(),
            read_errors: state.read_errors.clone(),
            selection,
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct BoundFacts<'a> {
    pub harness: HarnessId,
    pub pending: bool,
    pub offered: bool,
    pub error: Option<&'a str>,
    pub auth_required: bool,
    pub can_sign_in: bool,
}

impl<'a> BoundFacts<'a> {
    pub fn of_state(state: &'a ModelCatalogState, harness: HarnessId) -> Self {
        Self {
            harness,
            pending: HARNESS_ORDER.contains(&harness) && !state.settled(&[harness]),
            offered: state.catalog.models.contains_key(&harness),
            error: state
                .error(&harness)
                .or_else(|| state.read_errors.get(&harness).map(String::as_str)),
            auth_required: false,
            can_sign_in: false,
        }
    }

    fn of_input(input: &'a Input, harness: HarnessId) -> Self {
        Self {
            harness,
            pending: input.pending.contains(&harness),
            offered: input.catalog.models.contains_key(&harness),
            error: input
                .catalog
                .errors
                .get(&harness)
                .or_else(|| input.read_errors.get(&harness))
                .map(String::as_str),
            auth_required: input.auth_required.contains(&harness),
            can_sign_in: input.sign_in.contains(&harness),
        }
    }

    pub fn decide(&self) -> Decision {
        if self.pending {
            return Decision::Waiting;
        }
        if self.offered && self.error.is_none() && !self.auth_required {
            return Decision::Bound;
        }
        Decision::Blocked {
            failure: Failure {
                harness: self.harness,
                message: self
                    .error
                    .unwrap_or("This CLI is unavailable on this machine.")
                    .to_owned(),
                action: if self.auth_required && self.can_sign_in {
                    Action::SignIn
                } else {
                    Action::Retry
                },
            },
        }
    }
}

pub fn failed_first_start(blocks: &[Arc<Block>]) -> Option<&str> {
    let mut turns = blocks.iter().filter_map(|block| match block.as_ref() {
        Block::User(user) => Some((user.id.as_str(), user.turn.as_ref()?)),
        _ => None,
    });
    let (id, turn) = turns.next()?;
    (turns.next().is_none() && turn.state == TurnState::Failed && turn.accepted_at.is_none())
        .then_some(id)
}

pub fn model_auth_required(blocks: &[Arc<Block>], harness: HarnessId) -> bool {
    let mut auth = false;
    for block in blocks.iter().rev() {
        match block.as_ref() {
            Block::System(system) => auth |= system.auth_required,
            Block::User(user) => {
                return auth
                    && user
                        .turn_model
                        .as_ref()
                        .is_none_or(|model| model.harness == harness);
            }
            _ => {}
        }
    }
    auth
}

pub fn fallback_room(list: &[FallbackModel], visible: &[VisibleFallback]) -> Vec<FallbackModel> {
    if !can_add_fallback(list)
        && let Some(index) =
            (0..list.len()).find(|index| !visible.iter().any(|row| row.raw_index == *index))
    {
        return remove_fallback(list, index);
    }
    list.to_vec()
}

pub fn edit_visible_fallback(
    list: &[FallbackModel],
    visible: &[usize],
    index: usize,
    target: Option<usize>,
) -> Vec<FallbackModel> {
    let Some(&raw_index) = visible.get(index) else {
        return list.to_vec();
    };
    let Some(target) = target else {
        return remove_fallback(list, raw_index);
    };
    if target >= visible.len() {
        return list.to_vec();
    }
    let mut result = list.to_vec();
    let mut entries: Vec<_> = visible.iter().map(|&slot| list[slot].clone()).collect();
    let moved = entries.remove(index);
    entries.insert(target, moved);
    for (&slot, entry) in visible.iter().zip(entries) {
        result[slot] = entry;
    }
    result
}

pub fn new_model_selection(
    defaults: &ModelDefaults,
    last: &LastUsedModel,
    picks: &[Preference],
) -> Selection {
    let last_pick = last
        .harness
        .zip(last.model.as_ref())
        .map(|(harness, model)| Preference {
            harness,
            model: Some(model.clone()),
            model_settings: last
                .settings_by_harness
                .get(&harness)
                .cloned()
                .unwrap_or_default(),
            runtime_mode: Some(new_chat_access(&ModelDefaults::default(), last)),
        });
    let mode = Some(new_chat_access(defaults, last));
    let preferred = picks.first().cloned().or_else(|| {
        defaults
            .default_harness
            .map(|harness| Preference {
                harness,
                model: defaults.default_models.get(&harness).cloned(),
                model_settings: defaults
                    .default_model_settings
                    .get(&harness)
                    .cloned()
                    .unwrap_or_default(),
                runtime_mode: mode,
            })
            .or_else(|| {
                last_pick.clone().map(|last| Preference {
                    runtime_mode: mode,
                    ..last
                })
            })
    });
    let recent = picks.iter().skip(1).cloned().chain(last_pick).collect();
    Selection::Draft {
        preferred,
        recent,
        default_runtime_mode: mode,
    }
}

pub fn resolve_model_availability(input: &Input) -> Availability {
    let verified = |harness: &HarnessId| {
        !input.pending.contains(harness)
            && !input.catalog.errors.contains_key(harness)
            && !input.read_errors.contains_key(harness)
            && !input.auth_required.contains(harness)
    };
    let failure = |harness: HarnessId, message: &str| Failure {
        harness,
        message: message.to_owned(),
        action: if input.auth_required.contains(&harness) && input.sign_in.contains(&harness) {
            Action::SignIn
        } else {
            Action::Retry
        },
    };
    let bound_failed = matches!(
        &input.selection,
        Selection::Bound { harness } if matches!(
            BoundFacts::of_input(input, *harness).decide(),
            Decision::Blocked { .. }
        )
    );
    let models: BTreeMap<_, _> = HARNESS_ORDER
        .into_iter()
        .filter_map(|harness| {
            let offered = input.catalog.models.get(&harness)?;
            (!bound_failed
                && verified(&harness)
                && !input.hidden.contains(&harness)
                && !offered.is_empty())
            .then(|| (harness, offered.clone()))
        })
        .collect();
    let find =
        |harness: &HarnessId, id: &str| models.get(harness)?.iter().find(|model| model.id == id);
    let fallback = |harness: &HarnessId| {
        input
            .default_ids
            .get(harness)
            .and_then(|id| find(harness, id))
            .or_else(|| models.get(harness)?.first())
    };
    let exact =
        |preference: &Preference| match preference.model.as_deref().filter(|id| !id.is_empty()) {
            Some(id) => find(&preference.harness, id),
            None => fallback(&preference.harness),
        };
    let chosen =
        |model: &AgentModel, preference: Option<&Preference>, source, mode: Option<RuntimeMode>| {
            let runtime_mode = mode
                .filter(|mode| *mode != RuntimeMode::Unknown)
                .unwrap_or(RuntimeMode::Supervised);
            let settings = preference.map(|value| &value.model_settings);
            Decision::Chosen {
                source,
                effective: EffectiveModel {
                    harness: model.harness,
                    model: model.id.clone(),
                    model_settings: project_model_settings(
                        &model.settings,
                        settings.unwrap_or(&BTreeMap::new()),
                    ),
                    runtime_mode,
                },
            }
        };
    let selection = if let Some(message) = &input.connection
        && input.catalog.models.is_empty()
        && input.catalog.errors.is_empty()
    {
        Decision::ReadFailed {
            message: message.clone(),
        }
    } else {
        match &input.selection {
            Selection::Offers => Decision::Offers,
            Selection::Pick { preference, access } => {
                exact(preference).map_or(Decision::Waiting, |model| {
                    let mode = if *access == RuntimeMode::Auto
                        && !matches!(model.harness.as_str(), "claude" | "codex" | "antigravity")
                    {
                        RuntimeMode::Supervised
                    } else {
                        *access
                    };
                    chosen(model, Some(preference), Source::Preferred, Some(mode))
                })
            }
            Selection::Bound { harness } => BoundFacts::of_input(input, *harness).decide(),
            Selection::Draft {
                preferred,
                recent,
                default_runtime_mode,
            } => {
                if let Some(model) = preferred.as_ref().and_then(exact) {
                    chosen(
                        model,
                        preferred.as_ref(),
                        Source::Preferred,
                        preferred.as_ref().and_then(|kept| kept.runtime_mode),
                    )
                } else if input.pending.iter().any(|id| !input.hidden.contains(id)) {
                    Decision::Waiting
                } else if let Some((preference, model)) =
                    recent.iter().find_map(|p| exact(p).map(|model| (p, model)))
                {
                    chosen(model, Some(preference), Source::Recent, None)
                } else if let Some(model) = HARNESS_ORDER.iter().find_map(fallback) {
                    chosen(
                        model,
                        None,
                        Source::Default,
                        if preferred.is_none() {
                            *default_runtime_mode
                        } else {
                            None
                        },
                    )
                } else if let Some(message) = HARNESS_ORDER
                    .iter()
                    .find_map(|id| input.read_errors.get(id))
                {
                    Decision::ReadFailed {
                        message: message.clone(),
                    }
                } else {
                    Decision::Empty {
                        failures: HARNESS_ORDER
                            .iter()
                            .filter(|id| !input.hidden.contains(id))
                            .filter_map(|id| {
                                input
                                    .catalog
                                    .errors
                                    .get(id)
                                    .map(|message| failure(*id, message))
                            })
                            .collect(),
                    }
                }
            }
        }
    };
    let visible = |prefs: &[FavoriteModel]| {
        prefs
            .iter()
            .filter(|entry| find(&entry.harness, &entry.model).is_some())
            .cloned()
            .collect()
    };
    let fallbacks = input
        .fallbacks
        .iter()
        .enumerate()
        .filter_map(|(raw_index, entry)| {
            let model = find(&entry.harness, &entry.model)?;
            Some(VisibleFallback {
                raw_index,
                entry: FallbackModel {
                    model_settings: project_model_settings(&model.settings, &entry.model_settings),
                    ..entry.clone()
                },
            })
        })
        .collect();
    Availability {
        selection,
        favorites: visible(&input.favorites),
        recents: visible(&input.recents),
        fallbacks,
        models,
    }
}
