use super::*;

pub(super) fn commands(value: &Value) -> Result<Vec<Command>, String> {
    serde_json::from_value(value.clone()).map_err(|error| format!("not a command list: {error}"))
}

fn shown_skill(skill: &PickerSkill) -> Value {
    let mut shown = json!({
        "name": skill.name,
        "description": skill.description,
        "invocation": skill.invocation,
    });
    match &skill.kind {
        PickerKind::File {
            path,
            scope,
            harnesses,
        } => {
            shown["kind"] = json!("file");
            shown["path"] = json!(path);
            shown["scope"] = json!(scope.as_str());
            shown["harnesses"] = json!(harnesses.iter().map(|id| id.as_str()).collect::<Vec<_>>());
        }
        PickerKind::App => shown["kind"] = json!("app"),
        PickerKind::Native { source, input_hint } => {
            shown["kind"] = json!("native");
            shown["source"] = json!(source.as_str());
            if let Some(hint) = input_hint {
                shown["inputHint"] = json!(hint);
            }
        }
    }
    shown
}

pub(super) fn skills_commands_as_skills(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let skills = commands_as_skills(&commands(&input["commands"])?);
        Ok(Value::Array(skills.iter().map(shown_skill).collect()))
    })
}

pub(super) fn skills_merge_catalog(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let list: SkillList = serde_json::from_value(input.clone())
            .map_err(|error| format!("not a skill list: {error}"))?;
        let catalog = merge_catalog(&list);
        Ok(json!({
            "skills": catalog.skills.iter().map(shown_skill).collect::<Vec<_>>(),
            "truncated": catalog.truncated,
            "maxSkills": catalog.max_skills,
        }))
    })
}

pub(super) fn skills_slash_kinds(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let app = input["app"]
            .as_array()
            .ok_or("input.app is not an array")?
            .iter()
            .map(|command| {
                Ok(PickerSkill {
                    name: text_field(command, "name")?.to_owned(),
                    description: String::new(),
                    invocation: text_field(command, "invocation")?.to_owned(),
                    kind: PickerKind::App,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let skills: Vec<PickerSkill> = app
            .into_iter()
            .chain(commands_as_skills(&commands(&input["commands"])?))
            .collect();
        let kinds = slash_kinds(&skills);
        let mut seen = std::collections::HashSet::new();
        let entries: Vec<Value> = skills
            .iter()
            .filter(|skill| seen.insert(skill.invocation.as_str()))
            .map(|skill| {
                let kind = match kinds[&skill.invocation] {
                    SlashKind::Command => "command",
                    SlashKind::Skill => "skill",
                };
                json!([skill.invocation, kind])
            })
            .collect();
        Ok(Value::Array(entries))
    })
}

pub(super) fn zoned(input: &Value) -> Result<(jiff::tz::TimeZone, SystemDateText), String> {
    let zone = text_field(input, "zone")?;
    let tz = jiff::tz::TimeZone::get(zone).map_err(|error| format!("zone {zone}: {error}"))?;
    Ok((tz, SystemDateText::new(Some(text_field(input, "locale")?))))
}

pub(super) fn clock_format(input: &Value) -> Result<ClockFormat, String> {
    match text_field(input, "clock")? {
        "12h" => Ok(ClockFormat::TwelveHour),
        "24h" => Ok(ClockFormat::TwentyFourHour),
        other => Err(format!("input.clock is not 12h or 24h: {other}")),
    }
}

pub(super) fn time_relative(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let (tz, text) = zoned(input)?;
        let (value, now) = (whole_field(input, "value")?, whole_field(input, "now")?);
        Ok(json!(format_relative(value, now, &tz, &text)))
    })
}

pub(super) fn time_ago(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let (tz, text) = zoned(input)?;
        let (value, now) = (whole_field(input, "value")?, whole_field(input, "now")?);
        let style = match text_field(input, "style")? {
            "compact" => AgoStyle::Compact,
            "worded" => AgoStyle::Worded,
            other => return Err(format!("input.style is not compact or worded: {other}")),
        };
        Ok(json!(format_ago(value, now, style, &tz, &text)))
    })
}

pub(super) fn time_date(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let (tz, text) = zoned(input)?;
        let (at, now) = (whole_field(input, "at")?, whole_field(input, "now")?);
        Ok(json!(format_date(at, now, &tz, &text)))
    })
}

pub(super) fn time_clock(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let (tz, text) = zoned(input)?;
        let at = whole_field(input, "at")?;
        Ok(json!(format_clock(at, clock_format(input)?, &tz, &text)))
    })
}

pub(super) fn time_clock_text(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let (_, text) = zoned(input)?;
        let hhmm = text_field(input, "hhmm")?;
        Ok(json!(format_clock_text(hhmm, clock_format(input)?, &text)))
    })
}

pub(super) fn time_day_time(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let (tz, text) = zoned(input)?;
        let (at, now) = (whole_field(input, "at")?, whole_field(input, "now")?);
        Ok(json!(format_day_time(
            at,
            now,
            clock_format(input)?,
            &tz,
            &text
        )))
    })
}

pub(super) fn time_day_label(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let (tz, text) = zoned(input)?;
        let (at, now) = (whole_field(input, "at")?, whole_field(input, "now")?);
        Ok(json!(format_day_label(at, now, &tz, &text)))
    })
}

pub(super) fn search_merge(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let lists: Vec<Vec<AppSearchHit>> = typed(&input["lists"], "hit list")?;
        let scope: SearchScope = typed(&input["scope"], "search scope")?;
        Ok(json!(flatten_grouped(group_hits(merge_hits(lists), scope))))
    })
}

pub(super) fn shortcuts_resolve(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let event: ShortcutEvent = typed(&input["event"], "shortcut event")?;
        let physical: Option<String> = typed(&input["physical"], "physical chord")?;
        let overrides: Vec<(String, KeybindingOverride)> = input["overrides"]
            .as_object()
            .ok_or("input.overrides is not an object")?
            .iter()
            .map(|(command, entry)| Ok((command.clone(), typed(entry, "keybinding override")?)))
            .collect::<Result<_, String>>()?;
        let is_composing = input["isComposing"].as_bool().ok_or("input.isComposing")?;
        let local_files = input["localFiles"].as_bool().ok_or("input.localFiles")?;
        let visible: HashSet<&str> = app_keybindings()
            .iter()
            .map(|row| row.command.as_str())
            .filter(|command| local_files || *command != "App: New Window")
            .collect();
        let typed = default_event_chord(&event);
        let holders = custom_holders(&overrides, &visible);
        let press = KeyPress {
            overrides: &overrides,
            physical: physical.as_deref(),
            typed: &typed,
            holder: physical
                .as_deref()
                .and_then(|chord| holders.get(chord))
                .map(String::as_str),
        };
        let pressed: Vec<&str> = app_keybindings()
            .iter()
            .map(|row| row.command.as_str())
            .filter(|command| command_pressed(command, &press))
            .collect();
        Ok(json!({
            "typed": typed,
            "holder": press.holder,
            "pressed": pressed,
            "app": app_shortcut_for(&press, is_composing, local_files),
            "scope": search_scope_shortcut_for(&press, is_composing),
            "zoom": zoom_action_for(&press, is_composing),
        }))
    })
}

pub(super) fn shortcuts_defaults(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |_| Ok(json!(app_keybindings())))
}

pub(super) fn time_elapsed(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let elapsed = match &input["elapsedMs"] {
            Value::Null => None,
            other => Some(
                other
                    .as_i64()
                    .ok_or_else(|| format!("input.elapsedMs is not a whole number: {other}"))?,
            ),
        };
        Ok(json!(format_elapsed(elapsed)))
    })
}

fn metric_locale(input: &Value) -> Result<(), String> {
    match input["locale"].as_str() {
        Some("en-US") => Ok(()),
        other => Err(format!(
            "input.locale is {other:?}; the Rust compact count is en-US only"
        )),
    }
}

pub(super) fn turn_metrics_count(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        metric_locale(input)?;
        let value = input["value"]
            .as_f64()
            .ok_or_else(|| format!("input.value is not a number: {}", input["value"]))?;
        Ok(json!(format_metric_count(value)))
    })
}

fn native_agent_input(value: &Value) -> Result<NativeAgent, String> {
    serde_json::from_value(value.clone()).map_err(|error| format!("agent does not decode: {error}"))
}

pub(super) fn native_agents_status(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let status = native_agent_status(&native_agent_input(&input["agent"])?);
        let kind = match status.kind {
            NativeStatusKind::Running => "running",
            NativeStatusKind::Waiting => "waiting",
            NativeStatusKind::Ended => "ended",
            NativeStatusKind::Unavailable => "unavailable",
            NativeStatusKind::Unknown => "unknown",
        };
        let mut output = json!({ "kind": kind, "failed": status.failed });
        if let Some(words) = status.words {
            let field = if status.kind == NativeStatusKind::Running {
                "tag"
            } else {
                "label"
            };
            output[field] = json!(words);
        }
        Ok(output)
    })
}

pub(super) fn native_agents_for_call_cases(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let agents = input["agents"]
            .as_array()
            .ok_or("input.agents is not a list")?
            .iter()
            .map(native_agent_input)
            .collect::<Result<Vec<_>, _>>()?;
        let linked = native_agents_for_call(&agents, text_field(input, "callId")?);
        Ok(json!(
            linked
                .iter()
                .map(|agent| agent.id.as_str())
                .collect::<Vec<_>>()
        ))
    })
}

pub(super) fn pairing_qr_path(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let qr = serde_json::from_value(input["qr"].clone())
            .map_err(|error| format!("input.qr does not decode: {error}"))?;
        Ok(match qr_path(&qr) {
            None => Value::Null,
            Some(modules) => json!({
                "side": modules.side,
                "d": modules
                    .dark
                    .iter()
                    .map(|rect| format!("M{} {}h1v1h-1z", rect.x, rect.y))
                    .collect::<String>(),
            }),
        })
    })
}

pub(super) fn pairing_minted_at(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let expires_at = input["expiresAt"].as_i64().ok_or_else(|| {
            format!(
                "input.expiresAt is not a whole number: {}",
                input["expiresAt"]
            )
        })?;
        Ok(json!(minted_at(expires_at)))
    })
}

pub(super) fn subagents_name(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let label = text_field(input, "label")?;
        Ok(json!({ "brief": subagent_brief(label), "name": subagent_name(label) }))
    })
}

pub(super) fn turn_metrics_summary_cases(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        metric_locale(input)?;
        let metrics = serde_json::from_value(input["metrics"].clone())
            .map_err(|error| format!("input.metrics does not decode: {error}"))?;
        let elapsed = match &input["elapsedMs"] {
            Value::Null => None,
            other => Some(
                other
                    .as_f64()
                    .ok_or_else(|| format!("input.elapsedMs is not a number: {other}"))?,
            ),
        };
        Ok(match turn_metrics_summary(&metrics, elapsed) {
            Some(summary) => json!({ "headline": summary.headline, "detail": summary.detail }),
            None => Value::Null,
        })
    })
}
