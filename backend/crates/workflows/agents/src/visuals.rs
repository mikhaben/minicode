use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::actions::from_backend;
use crate::contract::{self, AgentFailure};
use crate::service::AgentService;
use minicode_protocol::AppId;
use minicode_protocol::agent::AgentErrorCode;
use minicode_protocol::visuals::{
    BLOCKS, COLOR_TOKENS, COMPONENT_KINDS, LABEL_CHARS, SPEC_BYTES, SVG_BYTES, VISUAL_COLORS,
};
use minicode_sessions::agents::AgentMode;
use minicode_sessions::agents::grants::TurnGrant;
use minicode_sessions::api::VisualShow;
use minicode_transcript::visuals::schema::{
    branches, definition, object_shape, resolve, tag_of, type_name,
};
use minicode_transcript::visuals::{VisualError, parse_spec};

impl AgentService {
    pub(crate) async fn show_visual(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
    ) -> Result<Value, AgentFailure> {
        let invalid = |message: String| AgentFailure::new(AgentErrorCode::InvalidInput, message);
        let title = input
            .get("title")
            .and_then(Value::as_str)
            .map(|title| title.trim().to_owned());
        if title.as_deref() == Some("") {
            return Err(invalid("--title must not be blank".to_owned()));
        }
        if let Some(title) = &title {
            let chars = title.chars().count();
            if chars > LABEL_CHARS {
                return Err(AgentFailure::new(
                    AgentErrorCode::Limit,
                    format!(
                        "The title is too long: visual_title_chars={LABEL_CHARS}, asked for {chars}"
                    ),
                ));
            }
        }
        let blocks = match input.get("spec") {
            Some(spec) => Some(parse_spec(spec).map_err(refused_spec)?.blocks),
            None => None,
        };
        let revised = input.get("id").and_then(Value::as_str).map(str::to_owned);
        let show = match revised {
            Some(id) if title.is_none() && blocks.is_none() => {
                return Err(invalid(format!(
                    "Nothing to change: minicode-cli visuals show --id {id} --spec-file <path> \
                     [--title <title>]"
                )));
            }
            Some(id) => VisualShow {
                id,
                revise: true,
                title,
                blocks,
            },
            None if title.is_none() || blocks.is_none() => {
                return Err(invalid(
                    "A new visual needs --title and --spec. Example: minicode-cli visuals show \
                     --title 'Gate time' --spec-file visual.json; minicode-cli help visuals lists \
                     the blocks."
                        .to_owned(),
                ));
            }
            None => VisualShow {
                id: format!("visual-{}", Uuid::new_v4()),
                revise: false,
                title,
                blocks,
            },
        };
        self.guard(grant)?;
        let shown = self
            .sessions
            .show_visual(grant.clone(), show)
            .await
            .map_err(from_backend)?;
        let id = &shown.id;
        let next = format!(
            "Shown in your reply where you ran this; refer to it instead of repeating its data. \
             Revise it in place: minicode-cli visuals show --id {id} --spec-file <path>"
        );
        Ok(json!({
            "id": shown.id,
            "revision": shown.revision,
            "title": shown.title,
            "next": next,
        }))
    }
}

fn refused_spec(error: VisualError) -> AgentFailure {
    let code = if error.limit {
        AgentErrorCode::Limit
    } else {
        AgentErrorCode::InvalidInput
    };
    let at = if error.path.is_empty() {
        String::new()
    } else {
        format!(" at {}", error.path)
    };
    AgentFailure::new(
        code,
        format!(
            "Invalid --spec{at}: {}. Nothing was shown. minicode-cli help visuals <block> lists a \
             block's fields.",
            error.message
        ),
    )
    .with_data(json!({ "path": error.path }))
}

pub(crate) fn visuals_help(
    mode: AgentMode,
    app: AppId,
    action: &str,
) -> Option<Result<Value, AgentFailure>> {
    if action == "visuals" {
        return Some(contract::command_help(mode, app, action).map(group_help));
    }
    let kind = action.strip_prefix("visuals.")?;
    if kind == "show" {
        return None;
    }
    if !contract::allows(mode, app, "visuals.show") {
        return Some(contract::command_help(mode, app, "visuals.show"));
    }
    Some(block_help(kind).ok_or_else(|| {
        AgentFailure::new(
            AgentErrorCode::InvalidInput,
            format!(
                "There is no visual block {kind}. Blocks: {}",
                COMPONENT_KINDS.join(", ")
            ),
        )
    }))
}

fn group_help(mut help: Value) -> Value {
    help["blocks"] = Value::Array(
        component_branches()
            .map(|(kind, branch)| json!(format!("{kind}: {}", describe(branch))))
            .collect(),
    );
    help["rules"] = json!(format!(
        "--spec is {{\"blocks\": [...]}}, at most {SPEC_BYTES} bytes: 1 to {BLOCKS} blocks top to \
         bottom, counting those inside rows. A row holds two other blocks side by side, never \
         another row. Unknown kinds and fields are refused, and nothing is shown until the whole \
         description is valid. Send data, not markup: the app draws each block in its own look, \
         and a visual is static, with nothing for the user to answer. An svg block is a static \
         drawing of at most {SVG_BYTES} bytes that starts at <svg: no declaration, comment, \
         script, event attribute, foreignObject, animation, <style> or external reference, and a \
         <use> points at shapes, never at another <use> and never inside a pattern, mask, clip \
         path or marker; text sits in <text>; each attribute appears once; a colour is a literal \
         or exactly var(--token), with a token of {}.",
        COLOR_TOKENS.join(", ")
    ));
    help["colors"] = json!(format!(
        "A part that takes a colour names one of {}, the app's own accent list, which each \
         client draws from its theme; absent, the client assigns them in that order. Callouts \
         and a stat's change keep the colour of their meaning.",
        VISUAL_COLORS.join(", ")
    ));
    help["markdown"] = json!(
        "Tables, lists, key-value facts, steps, timelines and comparisons go in your reply as \
         Markdown (a Markdown table for anything tabular), not in a visual."
    );
    help["more"] =
        json!("minicode-cli help visuals <block> lists a block's fields with an example.");
    help
}

fn component_branches() -> impl Iterator<Item = (&'static str, &'static Value)> {
    definition("Component")
        .and_then(|component| branches(component))
        .into_iter()
        .flatten()
        .filter_map(|branch| tag_of(branch, "kind").map(|kind| (kind, branch)))
}

fn describe(schema: &Value) -> String {
    let text = schema.get("description").and_then(Value::as_str);
    text.unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn block_help(kind: &str) -> Option<Value> {
    let (_, branch) = component_branches().find(|(known, _)| *known == kind)?;
    let mut nested = Map::new();
    let fields = fields_of(branch, &mut nested);
    let mut colored = Vec::new();
    coloured_parts("", &Value::Object(fields.clone()), &mut colored);
    coloured_parts("", &Value::Object(nested.clone()), &mut colored);
    let mut help = json!({
        "block": kind,
        "does": describe(branch),
        "fields": fields,
        "types": nested,
        "example": example(kind),
    });
    if !colored.is_empty() {
        help["colors"] = json!(format!(
            "{} take one of {}",
            colored.join(", "),
            VISUAL_COLORS.join(", ")
        ));
    }
    Some(help)
}

fn fields_of(schema: &Value, nested: &mut Map<String, Value>) -> Map<String, Value> {
    let shape = object_shape(schema);
    let mut fields = Map::new();
    for (name, property) in &shape.properties {
        if property.get("const").is_some() {
            continue;
        }
        collect_nested(property, nested);
        let mut line = type_name(property);
        if shape.required.contains(name) {
            line.push_str(", required");
        }
        if let Some(bounds) = bounds(property) {
            line.push_str(", ");
            line.push_str(&bounds);
        }
        let description = describe(property);
        if !description.is_empty() {
            line.push_str(": ");
            line.push_str(&description);
        }
        fields.insert((*name).to_owned(), Value::String(line));
    }
    fields
}

fn coloured_parts(at: &str, rendered: &Value, found: &mut Vec<String>) {
    let palette = VISUAL_COLORS.join("|");
    let Some(fields) = rendered.as_object() else {
        return;
    };
    for (name, value) in fields {
        let path = if at.is_empty() {
            name.clone()
        } else {
            format!("{at}.{name}")
        };
        match value {
            Value::String(line) if line.contains(&palette) => found.push(path),
            Value::Object(_) => coloured_parts(&path, value, found),
            _ => {}
        }
    }
}

fn bounds(property: &Value) -> Option<String> {
    let property = match property.get("anyOf").and_then(Value::as_array) {
        Some(options) => options
            .iter()
            .find(|option| option.get("type").and_then(Value::as_str) != Some("null"))?,
        None => property,
    };
    let get = |key: &str| property.get(key).and_then(Value::as_u64);
    if let Some(max) = get("maxItems") {
        let min = get("minItems").unwrap_or(0);
        return Some(if min == max {
            format!("exactly {max} items")
        } else if min > 0 {
            format!("{min} to {max} items")
        } else {
            format!("at most {max} items")
        });
    }
    if let Some(max) = get("maxLength") {
        return Some(format!("at most {max} characters"));
    }
    property
        .get("minimum")
        .and_then(Value::as_f64)
        .map(|min| format!("from {min}"))
}

fn collect_nested(schema: &Value, nested: &mut Map<String, Value>) {
    let mut names = Vec::new();
    referenced(schema, &mut names);
    for name in names {
        if name == "Component" || nested.contains_key(&name) {
            continue;
        }
        let Some(target) = definition(&name) else {
            continue;
        };
        nested.insert(name.clone(), Value::Null);
        if resolve(target).get("properties").is_none() {
            nested.remove(&name);
            continue;
        }
        let rendered = Value::Object(fields_of(target, nested));
        nested.insert(name, rendered);
    }
}

fn referenced(schema: &Value, names: &mut Vec<String>) {
    match schema {
        Value::Object(fields) => {
            if let Some(target) = fields.get("$ref").and_then(Value::as_str)
                && let Some(name) = target.strip_prefix("#/$defs/")
            {
                names.push(name.to_owned());
            }
            for (key, value) in fields {
                if key != "$ref" {
                    referenced(value, names);
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| referenced(item, names)),
        _ => {}
    }
}

pub(crate) fn example(kind: &str) -> Value {
    let block = match kind {
        "stats" => json!({ "kind": "stats", "tiles": [
            { "label": "Gate time", "value": "6m 12s", "delta": "-48s vs main", "trend": "down",
              "upIsGood": false, "spark": [7.9, 7.6, 7.1, 6.2], "sparkColor": "blue" },
            { "label": "Tests passed", "value": "683", "delta": "+12", "trend": "up" }
        ] }),
        "meters" => json!({ "kind": "meters", "title": "Usage", "meters": [
            { "label": "Context window", "value": 142, "max": 200, "text": "142K of 200K",
              "mark": 160, "color": "violet" }
        ] }),
        "chart" => json!({ "kind": "chart", "title": "Frame time by screen", "type": "bar",
            "labels": ["Feed", "Diff", "Terminal"], "unit": "ms",
            "series": [{ "name": "p50", "values": [5.1, 7.4, 6.0] },
                       { "name": "p95", "values": [9.6, 14.2, 11.8], "color": "amber" }],
            "reference": { "value": 8.3, "label": "8.3 ms budget" } }),
        "callout" => json!({ "kind": "callout", "tone": "warning",
            "text": "Installing restarts the daemon." }),
        "svg" => json!({ "kind": "svg", "title": "Flow",
            "svg": "<svg viewBox=\"0 0 200 60\"><rect x=\"4\" y=\"14\" width=\"80\" height=\"32\" rx=\"8\" fill=\"var(--surface)\" stroke=\"var(--hairline)\"/><text x=\"44\" y=\"35\" text-anchor=\"middle\" fill=\"var(--text)\">Push</text><path d=\"M88 30H150\" stroke=\"var(--accent)\" stroke-width=\"2\"/></svg>" }),
        "row" => json!({ "kind": "row", "blocks": [
            { "kind": "stats", "tiles": [{ "label": "Branch", "value": "release/0.14" }] },
            { "kind": "meters", "meters": [{ "label": "Disk", "value": 58, "max": 64 }] }
        ] }),
        _ => return Value::Null,
    };
    json!({ "blocks": [block] })
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_protocol::minibot::MINIBOT_APP;
    use minicode_protocol::visuals::Component;

    const MINICODE: AppId = AppId::new("minicode");

    #[test]
    fn every_block_kind_has_help_with_fields_and_an_example_that_is_shown_as_written() {
        let listed: Vec<&str> = component_branches().map(|(kind, _)| kind).collect();
        assert_eq!(listed, COMPONENT_KINDS);
        for kind in COMPONENT_KINDS {
            let help = block_help(kind).unwrap();
            assert!(!help["does"].as_str().unwrap().is_empty(), "{kind}");
            assert!(!help["fields"].as_object().unwrap().is_empty(), "{kind}");
            let spec = parse_spec(&help["example"]).unwrap_or_else(|error| {
                panic!("the {kind} example is refused: {error}");
            });
            assert_eq!(spec.blocks[0].kind(), kind);
            assert!(!matches!(spec.blocks[0], Component::Unknown(_)));
        }
    }

    #[test]
    fn group_help_lists_the_command_and_one_line_per_block_with_the_limits() {
        for app in [MINICODE, MINIBOT_APP] {
            for mode in [AgentMode::Own, AgentMode::Orchestrate, AgentMode::Operator] {
                let help = visuals_help(mode, app, "visuals").unwrap().unwrap();
                let commands = help["commands"].as_array().unwrap();
                assert_eq!(commands.len(), 1, "{help}");
                assert_eq!(commands[0]["command"], "visuals show");
                let blocks = help["blocks"].as_array().unwrap();
                assert_eq!(blocks.len(), COMPONENT_KINDS.len());
                assert!(
                    blocks
                        .iter()
                        .all(|line| !line.as_str().unwrap().contains('\n'))
                );
                let colors = help["colors"].as_str().unwrap();
                assert!(colors.contains(&VISUAL_COLORS.join(", ")), "{colors}");
                assert!(
                    help["markdown"]
                        .as_str()
                        .unwrap()
                        .contains("Markdown table")
                );
                let rules = help["rules"].as_str().unwrap();
                for limit in [SPEC_BYTES, BLOCKS, SVG_BYTES] {
                    assert!(rules.contains(&limit.to_string()), "{limit} in {rules}");
                }
            }
        }
    }

    #[test]
    fn block_help_states_each_list_and_text_limit_from_the_schema() {
        let chart = block_help("chart").unwrap();
        let series = chart["fields"]["series"].as_str().unwrap();
        assert!(
            series.contains("at most 6 items") && series.contains("at least 1"),
            "{series}"
        );
        let labels = chart["fields"]["labels"].as_str().unwrap();
        assert!(
            labels.contains("at most 350 items") && labels.contains("at least 1"),
            "{labels}"
        );
        let values = chart["types"]["Series"]["values"].as_str().unwrap();
        assert!(
            values.contains("at most 350 items") && values.contains("each 0 or more"),
            "{values}"
        );
        let colors = chart["colors"].as_str().unwrap();
        assert!(
            colors.contains("Series.color") && colors.contains("Series.sliceColors"),
            "{colors}"
        );
        let stats = block_help("stats").unwrap();
        let colors = stats["colors"].as_str().unwrap();
        assert!(colors.contains("StatTile.color") && colors.contains("StatTile.sparkColor"));
        assert!(
            block_help("meters").unwrap()["colors"]
                .as_str()
                .unwrap()
                .contains("Meter.color")
        );
        assert!(block_help("callout").unwrap().get("colors").is_none());
        let svg = block_help("svg").unwrap();
        assert!(
            svg["fields"]["svg"]
                .as_str()
                .unwrap()
                .contains("var(--accent)")
        );
        assert!(
            visuals_help(AgentMode::Own, MINICODE, "visuals.form")
                .unwrap()
                .is_err()
        );
        assert!(visuals_help(AgentMode::Own, MINICODE, "visuals.show").is_none());
    }

    #[test]
    fn the_cli_field_text_names_the_spec_limit_the_validator_uses() {
        let help = contract::command_help(AgentMode::Own, MINICODE, "visuals.show").unwrap();
        let spec = help["fields"]["--spec"].as_str().unwrap();
        assert!(spec.contains(&SPEC_BYTES.to_string()), "{spec}");
        assert!(
            help["fields"]["--title"]
                .as_str()
                .unwrap()
                .contains(&LABEL_CHARS.to_string())
        );
    }
}
