use std::collections::BTreeMap;

use minicode_app_client::rules::models::{
    CurrentModel, FallbackAction, ModelCatalogState, ModelPickerTab, add_fallback,
    apply_fallback_action, can_add_fallback, fallback_action_of, fallback_actions,
    fallback_limit_text, is_effort_setting_id, matches_model_query, menu_visible_settings,
    model_picker_view, model_provider, move_fallback, next_fallback_candidate, picked_fallback,
    picker_harnesses, project_model_settings, remove_fallback, replace_fallback, toggled_favorites,
};
use minicode_protocol::HarnessId;
use minicode_protocol::sessions::{AgentModel, HostModelCatalog};
use minicode_protocol::settings::{FallbackModel, FavoriteModel};
use serde_json::{Value, json};

use super::super::{pure_cases, text_field, typed};
use super::accounts::to_json;

fn index(input: &Value) -> Result<usize, String> {
    input["index"]
        .as_u64()
        .and_then(|index| usize::try_from(index).ok())
        .ok_or_else(|| "input.index".to_owned())
}

pub fn availability(cases: &Value) -> Result<(), String> {
    use minicode_app_client::rules::model_availability::{Input, resolve_model_availability};
    pure_cases(cases, |input| {
        let input: Input = typed(input, "model availability")?;
        to_json(&resolve_model_availability(&input))
    })
}

pub fn picker(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        if let Some(view) = input.get("view") {
            let tab: Option<ModelPickerTab> = match view.get("tab") {
                Some(tab) => Some(typed(tab, "picker tab")?),
                None => None,
            };
            let catalog = HostModelCatalog {
                models: typed(&view["models"], "models")?,
                errors: view
                    .get("errors")
                    .map(|errors| typed(errors, "errors"))
                    .transpose()?
                    .unwrap_or_default(),
            };
            let harnesses: Vec<HarnessId> = typed(&view["harnesses"], "harnesses")?;
            let favorites: Vec<String> = typed(&view["favorites"], "favorites")?;
            let current = match view.get("current") {
                Some(current) => Some(CurrentModel {
                    id: text_field(current, "id")?,
                    harness: text_field(current, "harness")?,
                }),
                None => None,
            };
            return to_json(&model_picker_view(
                tab.as_ref(),
                text_field(view, "query")?,
                Some(&catalog),
                &harnesses,
                &favorites,
                current.as_ref(),
            ));
        }
        if let Some(case) = input.get("match") {
            let model: AgentModel = typed(&case["model"], "model")?;
            return Ok(json!(matches_model_query(
                &model,
                text_field(case, "query")?
            )));
        }
        if let Some(model) = input.get("provider") {
            let model: AgentModel = typed(model, "model")?;
            return to_json(&model_provider(&model));
        }
        if let Some(case) = input.get("harnesses") {
            let installed: Vec<String> = typed(&case["installed"], "installed")?;
            let hidden: Vec<String> = typed(&case["hidden"], "hidden")?;
            return to_json(&picker_harnesses(
                |harness| installed.iter().any(|id| id == harness),
                &hidden,
            ));
        }
        let case = &input["toggle"];
        let favorites: Vec<FavoriteModel> = typed(&case["favorites"], "favorites")?;
        let model: AgentModel = typed(&case["model"], "model")?;
        to_json(&toggled_favorites(&favorites, &model))
    })
}

pub fn settings(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        if let Some(id) = input["effortId"].as_str() {
            return Ok(json!(is_effort_setting_id(id)));
        }
        if let Some(model) = input.get("menu") {
            let model: AgentModel = typed(model, "model")?;
            let ids: Vec<&str> = menu_visible_settings(&model)
                .into_iter()
                .map(|setting| setting.id.as_str())
                .collect();
            return Ok(json!(ids));
        }
        let case = &input["project"];
        let model: AgentModel = typed(&case["model"], "model")?;
        let values: BTreeMap<String, String> = match case.get("values") {
            Some(values) => typed(values, "values")?,
            None => BTreeMap::new(),
        };
        to_json(&project_model_settings(&model.settings, &values))
    })
}

pub fn fallbacks(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let list =
            || -> Result<Vec<FallbackModel>, String> { typed(&input["list"], "fallback list") };
        let entry =
            || -> Result<FallbackModel, String> { typed(&input["entry"], "fallback entry") };
        match text_field(input, "op")? {
            "add" => to_json(&add_fallback(&list()?, entry()?)),
            "replace" => to_json(&replace_fallback(&list()?, index(input)?, entry()?)),
            "remove" => to_json(&remove_fallback(&list()?, index(input)?)),
            "move" => {
                let delta = input["delta"].as_i64().ok_or("input.delta")?;
                let delta = isize::try_from(delta).map_err(|error| error.to_string())?;
                to_json(&move_fallback(&list()?, index(input)?, delta))
            }
            "apply" => {
                let action: FallbackAction = typed(&input["action"], "fallback action")?;
                to_json(&apply_fallback_action(&list()?, index(input)?, action))
            }
            "visible" => {
                let visible: Vec<usize> = typed(&input["visible"], "visible slots")?;
                let target: Option<usize> = typed(&input["target"], "target")?;
                to_json(
                    &minicode_app_client::rules::model_availability::edit_visible_fallback(
                        &list()?,
                        &visible,
                        index(input)?,
                        target,
                    ),
                )
            }
            "actions" => {
                let length = input["length"].as_u64().ok_or("input.length")?;
                let length = usize::try_from(length).map_err(|error| error.to_string())?;
                to_json(&fallback_actions(index(input)?, length))
            }
            "actionOf" => to_json(&fallback_action_of(input["label"].as_str())),
            "limit" => {
                let list = list()?;
                Ok(json!({ "canAdd": can_add_fallback(&list), "text": fallback_limit_text(&list) }))
            }
            "next" => {
                let candidates: Vec<FallbackModel> = typed(&input["candidates"], "candidates")?;
                let primary: Option<FallbackModel> = match input.get("primary") {
                    Some(primary) => Some(typed(primary, "primary")?),
                    None => None,
                };
                to_json(&next_fallback_candidate(
                    &list()?,
                    &candidates,
                    primary.as_ref(),
                ))
            }
            "picked" => {
                let picked = &input["picked"];
                let harness: HarnessId = typed(&picked["harness"], "harness")?;
                let previous: Option<FallbackModel> = match input.get("previous") {
                    Some(previous) => Some(typed(previous, "previous")?),
                    None => None,
                };
                to_json(&picked_fallback(
                    harness,
                    text_field(picked, "id")?,
                    previous.as_ref(),
                ))
            }
            other => Err(format!("unknown fallback op {other}")),
        }
    })
}

pub fn catalog(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let steps = input["steps"].as_array().ok_or("input.steps")?;
        let mut state = ModelCatalogState::default();
        let mut states = vec![to_json(&state)?];
        for step in steps {
            let harness: HarnessId = typed(&step["harness"], "harness")?;
            if let Some(next) = state.loading(harness) {
                states.push(to_json(&next)?);
                state = next;
            }
            let next = match step.get("read") {
                Some(read) => {
                    let result: HostModelCatalog = typed(read, "model catalog")?;
                    state.read(harness, &result)
                }
                None => state.request_failed(harness, text_field(step, "fail")?),
            };
            if let Some(next) = next {
                states.push(to_json(&next)?);
                state = next;
            }
        }
        Ok(Value::Array(states))
    })
}
