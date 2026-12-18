use std::time::Duration;

use serde_json::{Value, json};

use super::{fresh_session_id, wire};
use minicode_harness::api::{
    CatalogContext, HarnessError, ModelInfo, ModelSetting, SettingChoice, SettingKind,
};
use minicode_harness::shared::jsonl::{HARNESS_LINE_BYTES, JsonlReader, JsonlWriter};
use minicode_harness::shared::output_tail::with_stderr;
use minicode_platform::process::{BinaryError, CommandSpec, LoginEnvironment, binary_version};

pub(crate) const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(15);

const INIT_REQUEST: &str = "mc_catalog_init";
const LIST_REQUEST: &str = "mc_list_models";

pub(crate) const ISOLATED_ENV: [(&str, &str); 3] = [
    ("ENABLE_CLAUDEAI_MCP_SERVERS", "false"),
    ("CLAUDE_CODE_AUTO_CONNECT_IDE", "0"),
    ("CLAUDE_CODE_IDE_SKIP_AUTO_INSTALL", "1"),
];

pub(crate) async fn discover(ctx: CatalogContext) -> Result<Vec<ModelInfo>, HarnessError> {
    let listed = match list_models(&ctx).await {
        Ok(models) => models,
        Err(HarnessError::Refused(refused)) => return Err(HarnessError::Refused(refused)),
        Err(_) => Vec::new(),
    };
    if !listed.is_empty() {
        return Ok(listed);
    }
    let login = LoginEnvironment::inherited_only(ctx.env);
    match binary_version(&ctx.binary, &login, &ctx.guard, &[]).await {
        Ok(version) => Ok(models_for_version(parse_version(&version))),
        Err(BinaryError::Refused(refused)) => Err(HarnessError::Refused(refused)),
        Err(error) => Err(HarnessError::Spawn {
            message: error.to_string(),
        }),
    }
}

async fn list_models(ctx: &CatalogContext) -> Result<Vec<ModelInfo>, HarnessError> {
    let mut env = ctx.env.clone();
    for (key, value) in ISOLATED_ENV {
        env.0.insert(key.into(), value.into());
    }
    let spec = CommandSpec {
        program: ctx.binary.clone(),
        args: wire::catalog_args(&fresh_session_id())
            .into_iter()
            .map(Into::into)
            .collect(),
        cwd: ctx.cwd.clone(),
        env,
    };
    let mut child = minicode_platform::process::spawn(spec, &ctx.guard)
        .map_err(minicode_harness::shared::spawn_error)?;
    let result = async {
        let stdin = child
            .stdin
            .take()
            .ok_or("Claude Code started without a stdin pipe")?;
        let mut writer = JsonlWriter::new(stdin);
        let mut reader = JsonlReader::new(&mut child.stdout, HARNESS_LINE_BYTES);
        let send = |id: &str, subtype: &str| wire::control_request(id, json!({"subtype": subtype}));
        writer
            .send(&send(INIT_REQUEST, "initialize"))
            .await
            .map_err(|e| e.to_string())?;
        let mut asked = false;
        loop {
            let rec = match reader.next_value().await {
                Ok(Some(Ok(rec))) => rec,
                Ok(Some(Err(_))) => continue,
                Ok(None) => return Err("Claude Code exited before it listed its models".into()),
                Err(error) => return Err(error.to_string()),
            };
            let ready = wire::is_init(&rec)
                || wire::control_reply(&rec).is_some_and(|r| r.id == INIT_REQUEST && r.ok);
            if ready && !asked {
                asked = true;
                writer
                    .send(&send(LIST_REQUEST, "list_models"))
                    .await
                    .map_err(|e| e.to_string())?;
            }
            if let Some(response) = wire::control_reply(&rec)
                && response.id == LIST_REQUEST
            {
                let rows = response
                    .payload
                    .and_then(|p| p.get("models").and_then(Value::as_array).cloned())
                    .unwrap_or_default();
                return Ok(models_from_list(&rows));
            }
        }
    };
    let (result, tail) = with_stderr(
        &mut child.stderr,
        tokio::time::timeout(DISCOVERY_TIMEOUT, result),
    )
    .await;
    let result = result.unwrap_or_else(|_| {
        Err(format!(
            "Claude catalog did not finish within {} s",
            DISCOVERY_TIMEOUT.as_secs()
        ))
    });
    if result.is_err()
        && let Some(diagnostic) = tail.text()
    {
        tracing::debug!(subsystem = "claude", %diagnostic, "catalog probe stderr");
    }
    if result.as_ref().map_or(true, Vec::is_empty) {
        child.terminate().await;
    }
    result.map_err(|message: String| HarnessError::Spawn { message })
}

fn models_from_list(rows: &[Value]) -> Vec<ModelInfo> {
    let mut models: Vec<ModelInfo> = Vec::new();
    for model in rows.iter().filter_map(model_from_row) {
        if !models.iter().any(|seen| seen.id == model.id) {
            models.push(model);
        }
    }
    models
}

fn model_from_row(row: &Value) -> Option<ModelInfo> {
    if !row.is_object() || row.get("disabled") == Some(&Value::Bool(true)) {
        return None;
    }
    let value = wire::str_field(row, "value").unwrap_or_default();
    if value.is_empty() || value == "default" || value.starts_with("cc-update-required") {
        return None;
    }
    let resolved = wire::str_field(row, "resolvedModel").unwrap_or_default();
    let (value_id, value_1m) = split_context(value);
    let (resolved_id, resolved_1m) = split_context(resolved);
    let id = launch_id(&value_id, &resolved_id);
    if id.is_empty() {
        return None;
    }
    let display = wire::str_field(row, "displayName").unwrap_or_default();
    let description = wire::str_field(row, "description").unwrap_or_default();
    Some(ModelInfo {
        name: picker_name(display, description, &id, &resolved_id),
        description: Some(description.trim().to_owned()).filter(|d| !d.is_empty()),
        provider: None,
        hidden: false,
        default: false,
        context_window: None,
        settings: settings_from_row(row, value_1m || resolved_1m),
        id,
    })
}

fn settings_from_row(row: &Value, context_1m: bool) -> Vec<ModelSetting> {
    let levels: Vec<&str> = row
        .get("supportedEffortLevels")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|level| !level.trim().is_empty())
        .collect();
    let flag = |key: &str| row.get(key) == Some(&Value::Bool(true));
    let mut settings = Vec::new();
    if flag("supportsEffort") || !levels.is_empty() {
        settings.push(effort_setting(&levels));
    } else if flag("supportsAdaptiveThinking") {
        settings.push(toggle("thinking", "Thinking"));
    }
    if flag("supportsFastMode") {
        settings.push(toggle("fast", "Fast"));
    }
    if context_1m {
        settings.push(context_setting("1m"));
    }
    settings
}

fn effort_setting(levels: &[&str]) -> ModelSetting {
    let known: Vec<&str> = levels
        .iter()
        .copied()
        .filter(|level| effort_label(level).is_some())
        .collect();
    let values = if known.is_empty() {
        vec!["low", "medium", "high", "max"]
    } else {
        known
    };
    let mut options: Vec<SettingChoice> = values
        .iter()
        .map(|value| SettingChoice::new(*value, effort_label(value).unwrap_or(value)))
        .collect();
    if values.contains(&"xhigh") {
        options.push(SettingChoice::new("ultracode", "Ultracode"));
    }
    options.push(SettingChoice::new("ultrathink", "Ultrathink"));
    let default = if values.contains(&"high") {
        "high"
    } else {
        values.first().copied().unwrap_or("high")
    };
    ModelSetting::select("effort", "Reasoning", default.into(), options)
}

fn effort_label(level: &str) -> Option<&'static str> {
    Some(match level {
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "Extra High",
        "max" => "Max",
        _ => return None,
    })
}

fn picker_name(display: &str, description: &str, fallback: &str, resolved: &str) -> String {
    let name = display.trim();
    let head = description.split('·').next().unwrap_or_default().trim();
    let mut picked = if !name.is_empty() {
        name
    } else if !head.is_empty() {
        head
    } else {
        fallback
    };
    if !head.is_empty()
        && !name.is_empty()
        && head.to_lowercase().starts_with(&name.to_lowercase())
        && head.len() > name.len()
    {
        picked = head;
    }
    qualify_alias(picked, resolved)
}

fn qualify_alias(name: &str, resolved: &str) -> String {
    let Some((family, version)) = resolved_name(resolved) else {
        return name.to_owned();
    };
    let (prefix, rest) = match name.get(..6) {
        Some(head) if head.eq_ignore_ascii_case("claude") => {
            let after = &name[6..];
            let spaces = after.len() - after.trim_start().len();
            if spaces == 0 {
                ("", name)
            } else {
                name.split_at(6 + spaces)
            }
        }
        _ => ("", name),
    };
    let Some(matched) = rest
        .get(..family.len())
        .filter(|m| m.eq_ignore_ascii_case(&family))
    else {
        return name.to_owned();
    };
    let suffix = &rest[family.len()..];
    if starts_with_version(suffix) {
        return name.to_owned();
    }
    format!("{prefix}{matched} {version}{suffix}")
}

fn starts_with_version(suffix: &str) -> bool {
    let trimmed = suffix.trim_start();
    if trimmed.len() == suffix.len() {
        return false;
    }
    let trimmed = trimmed.strip_prefix(['v', 'V']).unwrap_or(trimmed);
    trimmed.starts_with(|c: char| c.is_ascii_digit())
}

fn resolved_name(model: &str) -> Option<(String, String)> {
    let (id, _) = split_context(model);
    let rest = id
        .get(..7)
        .filter(|p| p.eq_ignore_ascii_case("claude-"))
        .map(|_| &id[7..])?;
    let parts: Vec<&str> = rest.split('-').collect();
    let is_version = |part: &&str| {
        !part.is_empty()
            && part
                .split('.')
                .all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
            && !(part.len() == 8 && part.chars().all(|c| c.is_ascii_digit()))
    };
    let start = parts
        .iter()
        .position(is_version)
        .filter(|start| *start > 0)?;
    let version: Vec<&str> = parts[start..]
        .iter()
        .take_while(|part| is_version(part))
        .flat_map(|part| part.split('.'))
        .collect();
    let family: Vec<String> = parts[..start]
        .iter()
        .map(|part| {
            let mut chars = part.chars();
            chars.next().map_or_else(String::new, |first| {
                first
                    .to_uppercase()
                    .chain(chars.as_str().to_lowercase().chars())
                    .collect()
            })
        })
        .collect();
    Some((family.join(" "), version.join(".")))
}

fn split_context(value: &str) -> (String, bool) {
    let value = value.trim();
    let cut = value.len().saturating_sub(4);
    if let (Some(id), Some(tail)) = (value.get(..cut), value.get(cut..))
        && tail.eq_ignore_ascii_case("[1m]")
    {
        let id = id.trim();
        if !id.is_empty() {
            return (id.to_owned(), true);
        }
    }
    (value.to_owned(), false)
}

fn launch_id(value_id: &str, resolved_id: &str) -> String {
    let native = if value_id.is_empty() {
        resolved_id
    } else {
        value_id
    };
    if native.is_empty() {
        return String::new();
    }
    if native.starts_with("claude-") || !native.chars().any(|c| c.is_ascii_digit()) {
        return native.to_owned();
    }
    if resolved_id.starts_with("claude-") {
        return resolved_id.to_owned();
    }
    format!("claude-{native}")
}

fn parse_version(output: &str) -> Option<[u64; 3]> {
    output
        .split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .find_map(|token| {
            let mut parts = token.split('.').filter(|p| !p.is_empty());
            let mut version = [0; 3];
            for slot in &mut version {
                *slot = parts.next()?.parse().ok()?;
            }
            Some(version)
        })
}

fn models_for_version(version: Option<[u64; 3]>) -> Vec<ModelInfo> {
    fallback_catalog()
        .into_iter()
        .filter(|model| match minimum_version(&model.id) {
            Some(minimum) => version.is_some_and(|version| version >= minimum),
            None => true,
        })
        .collect()
}

fn minimum_version(id: &str) -> Option<[u64; 3]> {
    Some(match id {
        "claude-haiku-5-5" => [2, 1, 293],
        "claude-opus-5-5" => [2, 1, 280],
        "claude-opus-5" => [2, 1, 219],
        "claude-sonnet-5" => [2, 1, 197],
        "claude-fable-5" => [2, 1, 169],
        "claude-opus-4-8" => [2, 1, 154],
        "claude-opus-4-7" => [2, 1, 111],
        _ => return None,
    })
}

fn fallback_catalog() -> Vec<ModelInfo> {
    let xhigh = || {
        effort_with(
            "high",
            &[
                "low",
                "medium",
                "high",
                "xhigh",
                "max",
                "ultracode",
                "ultrathink",
            ],
        )
    };
    let to_ultrathink = || effort_with("high", &["low", "medium", "high", "max", "ultrathink"]);
    let fast = || toggle("fast", "Fast");
    [
        (
            "claude-fable-5",
            "Claude Fable 5",
            vec![xhigh(), context_setting("1m")],
        ),
        (
            "claude-opus-5",
            "Claude Opus 5",
            vec![xhigh(), fast(), context_setting("1m")],
        ),
        (
            "claude-opus-5-5",
            "Claude Opus 5.5",
            vec![xhigh(), fast(), context_setting("1m")],
        ),
        (
            "claude-sonnet-5",
            "Claude Sonnet 5",
            vec![xhigh(), context_setting("200k")],
        ),
        ("claude-opus-4-8", "Claude Opus 4.8", vec![xhigh(), fast()]),
        (
            "claude-opus-4-7",
            "Claude Opus 4.7",
            vec![
                effort_with(
                    "xhigh",
                    &["low", "medium", "high", "xhigh", "max", "ultrathink"],
                ),
                fast(),
            ],
        ),
        (
            "claude-opus-4-6",
            "Claude Opus 4.6",
            vec![to_ultrathink(), fast(), context_setting("1m")],
        ),
        (
            "claude-sonnet-4-6",
            "Claude Sonnet 4.6",
            vec![to_ultrathink(), context_setting("200k")],
        ),
        (
            "claude-opus-4-5",
            "Claude Opus 4.5",
            vec![
                effort_with("high", &["low", "medium", "high", "max"]),
                fast(),
            ],
        ),
        ("claude-haiku-5-5", "Claude Haiku 5.5", vec![xhigh()]),
        (
            "claude-haiku-4-5",
            "Claude Haiku 4.5",
            vec![toggle("thinking", "Thinking")],
        ),
    ]
    .into_iter()
    .map(|(id, name, settings)| ModelInfo {
        id: id.into(),
        name: name.into(),
        description: None,
        provider: None,
        hidden: false,
        default: false,
        context_window: None,
        settings,
    })
    .collect()
}

fn effort_with(default: &str, values: &[&str]) -> ModelSetting {
    let options = values
        .iter()
        .map(|value| {
            let label = match *value {
                "ultracode" => "Ultracode",
                "ultrathink" => "Ultrathink",
                other => effort_label(other).unwrap_or(other),
            };
            SettingChoice::new(*value, label)
        })
        .collect();
    ModelSetting::select("effort", "Reasoning", default.into(), options)
}

fn toggle(id: &str, label: &str) -> ModelSetting {
    ModelSetting {
        id: id.into(),
        label: label.into(),
        kind: SettingKind::Toggle,
        default: "false".into(),
        options: vec![
            SettingChoice::new("true", "On"),
            SettingChoice::new("false", "Off"),
        ],
        description: None,
    }
}

fn context_setting(default: &str) -> ModelSetting {
    ModelSetting::select(
        "context",
        "Context",
        default.into(),
        vec![
            SettingChoice::new("200k", "200k"),
            SettingChoice::new("1m", "1M"),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const VERSION_TEXTS: [&str; 6] = [
        "claude 2.1.3 (Claude Code)",
        "v1..2.3",
        "99999999999999999999.1.2 then 4.5.6",
        "only 1.2 here",
        "1.2.3.4",
        "build-7.8.9-beta",
    ];

    #[test]
    fn a_version_skips_empty_pieces_and_overflowing_runs() {
        let read: Vec<_> = VERSION_TEXTS
            .iter()
            .map(|text| parse_version(text))
            .collect();
        assert_eq!(
            read,
            [
                Some([2, 1, 3]),
                Some([1, 2, 3]),
                Some([4, 5, 6]),
                None,
                Some([1, 2, 3]),
                Some([7, 8, 9])
            ]
        );
    }

    #[test]
    fn a_model_value_ending_in_multibyte_text_keeps_its_id_without_panicking() {
        assert_eq!(split_context("opus-é[1m]"), ("opus-é".to_owned(), true));
        assert_eq!(split_context("модель"), ("модель".to_owned(), false));
        assert_eq!(split_context("aé€"), ("aé€".to_owned(), false));
    }

    #[test]
    fn list_rows_map_to_launch_ids_and_names() {
        let rows = vec![
            json!({"value": "default", "displayName": "Default"}),
            json!({"value": "opus", "resolvedModel": "claude-opus-5-5", "displayName": "Opus", "description": "Opus · Most capable", "supportedEffortLevels": ["low", "high", "xhigh"], "supportsFastMode": true}),
            json!({"value": "opus-4-6[1m]", "displayName": "Opus 4.6 (1M)", "supportsAdaptiveThinking": true}),
            json!({"value": "cc-update-required-x", "displayName": "Update"}),
            json!({"value": "sonnet", "disabled": true}),
            json!({"value": "opus", "resolvedModel": "claude-opus-5-5", "displayName": "Opus again"}),
        ];
        let models = models_from_list(&rows);
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["opus", "claude-opus-4-6"]);
        assert_eq!(models[0].name, "Opus 5.5");
        assert_eq!(
            models[0].description.as_deref(),
            Some("Opus · Most capable")
        );
        let effort = &models[0].settings[0];
        let values: Vec<&str> = effort.options.iter().map(|o| o.value.as_str()).collect();
        assert_eq!(values, ["low", "high", "xhigh", "ultracode", "ultrathink"]);
        assert_eq!(effort.default, "high");
        assert_eq!(models[0].settings[1].id, "fast");
        let long: Vec<&str> = models[1].settings.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(long, ["thinking", "context"]);
    }

    #[test]
    fn the_fallback_table_follows_the_version() {
        let ids = |version| -> Vec<String> {
            models_for_version(version)
                .into_iter()
                .map(|m| m.id)
                .collect()
        };
        assert_eq!(parse_version("2.0.0 (Claude Code)"), Some([2, 0, 0]));
        assert_eq!(
            ids(Some([2, 0, 0])),
            [
                "claude-opus-4-6",
                "claude-sonnet-4-6",
                "claude-opus-4-5",
                "claude-haiku-4-5"
            ]
        );
        assert_eq!(ids(None), ids(Some([2, 0, 0])));
        assert!(ids(Some([2, 1, 280])).contains(&"claude-opus-5-5".to_owned()));
        assert!(!ids(Some([2, 1, 279])).contains(&"claude-opus-5-5".to_owned()));
        assert!(ids(Some([2, 1, 293])).contains(&"claude-haiku-5-5".to_owned()));
        assert!(!ids(Some([2, 1, 292])).contains(&"claude-haiku-5-5".to_owned()));
    }

    #[test]
    fn the_bundled_rows_and_the_fallback_table_name_the_same_models() {
        let fallback: Vec<(String, String, Option<[u64; 3]>)> = fallback_catalog()
            .into_iter()
            .map(|model| {
                let minimum = minimum_version(&model.id);
                (model.id, model.name, minimum)
            })
            .collect();
        let bundled: Vec<(&str, &str)> = super::super::MODELS
            .bundled
            .iter()
            .map(|model| (model.native_id.unwrap(), model.name))
            .collect();
        for (native, name) in &bundled {
            let row = fallback.iter().find(|row| row.0 == *native);
            let row = row.unwrap_or_else(|| panic!("{native} has no fallback row"));
            assert!(
                row.1 == *name || row.1 == format!("Claude {name}"),
                "{native}: {} vs {name}",
                row.1
            );
        }
        let fallback_only: Vec<&str> = fallback
            .iter()
            .filter(|row| bundled.iter().all(|(native, _)| row.0 != *native))
            .map(|row| row.0.as_str())
            .collect();
        assert_eq!(fallback_only, ["claude-opus-4-8", "claude-opus-4-7"]);
        let gated: Vec<(&str, [u64; 3])> = fallback
            .iter()
            .filter_map(|row| Some((row.0.as_str(), row.2?)))
            .collect();
        assert_eq!(
            gated,
            [
                ("claude-fable-5", [2, 1, 169]),
                ("claude-opus-5", [2, 1, 219]),
                ("claude-opus-5-5", [2, 1, 280]),
                ("claude-sonnet-5", [2, 1, 197]),
                ("claude-opus-4-8", [2, 1, 154]),
                ("claude-opus-4-7", [2, 1, 111]),
                ("claude-haiku-5-5", [2, 1, 293]),
            ]
        );
    }
}
