use std::cell::Cell;
use std::collections::HashMap;

use minicode_app_client::rules::diff::actions::{Range16, revert_chunk_text, stage_chunk_text};
use minicode_app_client::rules::diff::chunk::{DocChanges, build, update_b};
use minicode_app_client::rules::diff::line_diff::line_diff;
use minicode_app_client::rules::diff::merge::diff;
use minicode_app_client::rules::diff::unified::{
    FoldDirection, FoldReveal, UNIFIED_CONTEXT_DEFAULT, UNIFIED_FOLD_STEP, build_unified_file,
    expand_fold, revealed_fold,
};
use minicode_app_client::rules::diff::window::{flatten_visible_rows, layout_rows, window_rows};
use minicode_app_client::rules::diff::{Budget, Change, Clock, DiffConfig, Engine, Utf16Text};
use serde::Deserialize;
use serde_json::{Value, json};

use super::super::{pure_cases, text_field, typed};

const CLOCK_START: i64 = 1_000_000;

struct StepClock(Cell<i64>);

impl StepClock {
    fn new() -> Self {
        Self(Cell::new(CLOCK_START))
    }
}

impl Clock for StepClock {
    fn now_ms(&self) -> i64 {
        let now = self.0.get();
        self.0.set(now + 1);
        now
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum DocSpec {
    Text(String),
    Generated {
        template: String,
        count: usize,
        #[serde(default)]
        replace: Vec<(usize, String)>,
    },
}

fn doc_text(value: &Value, what: &str) -> Result<String, String> {
    Ok(match typed::<DocSpec>(value, what)? {
        DocSpec::Text(text) => text,
        DocSpec::Generated {
            template,
            count,
            replace,
        } => {
            let replaced: HashMap<usize, String> = replace.into_iter().collect();
            (0..count)
                .map(|index| {
                    replaced
                        .get(&index)
                        .cloned()
                        .unwrap_or_else(|| template.replace("{i}", &index.to_string()))
                })
                .collect()
        }
    })
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn engine_config<'c>(input: &Value, clock: &'c dyn Clock) -> Result<DiffConfig<'c>, String> {
    match text_field(input, "engine")? {
        "unified" => Ok(DiffConfig::unified(clock)),
        "editor" => Ok(DiffConfig::editor(clock)),
        other => Err(format!("input.engine is not unified or editor: {other}")),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MergeBudget {
    scan_limit: Option<i64>,
    timeout: Option<i64>,
}

pub fn merge(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let budget: MergeBudget = typed(&input["config"], "diff config")?;
        let clock = StepClock::new();
        let config = DiffConfig {
            engine: Engine::Characters(Budget {
                scan_limit: budget.scan_limit,
                timeout_ms: budget.timeout.unwrap_or(0),
            }),
            clock: &clock,
        };
        let (a, b) = (doc_text(&input["a"], "a")?, doc_text(&input["b"], "b")?);
        Ok(json!(diff(&units(&a), &units(&b), &config).changes))
    })
}

pub fn line_diffs(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let (a, b) = (doc_text(&input["a"], "a")?, doc_text(&input["b"], "b")?);
        Ok(json!(
            line_diff(&units(&a), &units(&b), &StepClock::new()).changes
        ))
    })
}

pub fn chunks(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let clock = StepClock::new();
        let config = engine_config(input, &clock)?;
        let a = Utf16Text::new(&doc_text(&input["a"], "a")?);
        let b = Utf16Text::new(&doc_text(&input["b"], "b")?);
        Ok(json!(build(&a, &b, &config)))
    })
}

pub fn update(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let clock = StepClock::new();
        let config = engine_config(input, &clock)?;
        let a = Utf16Text::new(&doc_text(&input["a"], "a")?);
        let before = Utf16Text::new(&doc_text(&input["b"], "b")?);
        let after = Utf16Text::new(text_field(input, "after")?);
        let changes = DocChanges {
            len: typed(&input["len"], "document length")?,
            ranges: typed::<Vec<Change>>(&input["ranges"], "changed ranges")?,
        };
        let chunks = build(&a, &before, &config);
        let updated = update_b(&chunks, &a, &after, &changes, &config);
        Ok(json!({ "updated": updated, "built": build(&a, &after, &config) }))
    })
}

pub fn unified(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let original = doc_text(&input["original"], "original")?;
        let current = doc_text(&input["current"], "current")?;
        let context: usize = typed(&input["context"], "context")?;
        Ok(json!(build_unified_file(
            &original,
            &current,
            context,
            &StepClock::new()
        )))
    })
}

pub fn fold_reveal(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let reveal: Option<FoldReveal> = typed(&input["reveal"], "fold reveal")?;
        let total: usize = typed(&input["total"], "total")?;
        let direction: FoldDirection = typed(&input["direction"], "direction")?;
        let step: Option<usize> = typed(&input["step"], "step")?;
        let expanded = expand_fold(reveal, total, direction, step.unwrap_or(UNIFIED_FOLD_STEP));
        Ok(json!({
            "expanded": expanded,
            "revealed": revealed_fold(total, Some(expanded)),
            "revealedInput": revealed_fold(total, reveal),
        }))
    })
}

pub fn window(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let original = doc_text(&input["original"], "original")?;
        let current = doc_text(&input["current"], "current")?;
        let file = build_unified_file(
            &original,
            &current,
            UNIFIED_CONTEXT_DEFAULT,
            &StepClock::new(),
        );
        let reveals: HashMap<String, FoldReveal> = typed(&input["reveals"], "fold reveals")?;
        let can_stage: bool = typed(&input["canStageHunk"], "canStageHunk")?;
        let number = |name: &str| typed::<f64>(&input[name], name);
        let rows = flatten_visible_rows(&file.blocks, |id| reveals.get(id).copied(), can_stage);
        let window = window_rows(
            &rows,
            number("viewTop")?,
            number("viewBottom")?,
            number("overscan")?,
            &layout_rows(&rows),
        );
        Ok(json!({ "rows": rows, "window": window }))
    })
}

fn selection(input: &Value) -> Result<Option<Range16>, String> {
    Ok(typed::<Option<(usize, usize)>>(
        &input["selection"]
            .as_object()
            .map_or(Value::Null, |range| json!([range["from"], range["to"]])),
        "selection",
    )?
    .map(|(from, to)| Range16 { from, to }))
}

pub fn stage_chunk(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let clock = StepClock::new();
        let config = engine_config(input, &clock)?;
        Ok(json!(stage_chunk_text(
            text_field(input, "original")?,
            text_field(input, "current")?,
            typed(&input["pos"], "pos")?,
            selection(input)?,
            &config,
        )))
    })
}

pub fn revert_chunk(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let clock = StepClock::new();
        Ok(json!(revert_chunk_text(
            text_field(input, "original")?,
            text_field(input, "current")?,
            typed(&input["pos"], "pos")?,
            selection(input)?,
            &DiffConfig::editor(&clock),
        )))
    })
}
