use super::*;

fn without_nulls(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(_, value)| !value.is_null())
                .map(|(key, value)| (key, without_nulls(value)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(without_nulls).collect()),
        other => other,
    }
}

fn sparse_cases(
    cases: &Value,
    omits: &[(&str, &str)],
    run: impl Fn(&Value) -> Result<Value, String>,
) -> Result<(), String> {
    typed_cases_omitting(
        cases,
        omits,
        |output| Ok(without_nulls(output.clone())),
        |input| run(input).map(without_nulls),
    )
}

fn face_hex(color: usize) -> String {
    format!("#{:06X}", minicode_theme::FACE_COLORS[color])
}

fn main_face(input: &Value) -> Option<minicode_minibot_logic::rules::subagents::MainFace> {
    let main = input.get("main")?;
    Some(minicode_minibot_logic::rules::subagents::MainFace {
        session_id: main["sessionId"].as_str().map(str::to_owned),
        shape: main["shape"].as_str().map(str::to_owned),
        color: main["color"].as_str().and_then(|hex| {
            minicode_theme::FACE_COLORS
                .iter()
                .position(|color| format!("#{color:06X}").eq_ignore_ascii_case(hex))
        }),
    })
}

fn subagent_row_json(row: &minicode_minibot_logic::rules::subagents::SubagentRow) -> Value {
    use minicode_minibot_logic::rules::subagents::{SubagentFace, SubagentKind};
    let face = match &row.face {
        SubagentFace::Session { session_id, mascot } => json!({
            "kind": "session", "sessionId": session_id,
            "mascot": { "shape": mascot.shape, "color": face_hex(mascot.color) },
        }),
        SubagentFace::Helper => json!({ "kind": "helper" }),
    };
    let mut shown = json!({
        "id": row.id, "title": row.title, "face": face, "view": view_json(&row.view), "reason": row.reason,
        "needsYou": row.needs_you, "busy": row.busy, "active": row.active, "priority": row.priority,
        "harness": row.harness, "model": row.model, "effort": row.effort, "at": row.at, "turnId": row.turn_id,
    });
    match &row.kind {
        SubagentKind::Agent {
            session_id,
            deleted,
            ..
        } => {
            shown["kind"] = json!("agent");
            shown["sessionId"] = json!(session_id);
            shown["deleted"] = json!(deleted);
        }
        SubagentKind::Builtin(run) => {
            shown["kind"] = json!("builtin");
            shown["run"] = json!({
                "id": run.id, "blockId": run.block_id, "native": run.native.as_ref().map(|native| &native.id),
                "name": run.name, "mascot": run.mascot, "brief": run.brief, "model": run.model,
                "state": run.state.as_str(), "status": status_json(&run.status), "tag": run.tag,
                "report": run.report, "startedAt": run.started_at,
            });
        }
    }
    shown
}

fn subagent_panel_of(
    input: &Value,
) -> Result<
    (
        minicode_protocol::sessions::HostSession,
        minicode_minibot_logic::rules::subagents::SubagentPanel,
    ),
    String,
> {
    let home: minicode_protocol::sessions::HostSession = typed(&input["home"], "home session")?;
    let watching: Option<minicode_protocol::agent::WatchedSessions> =
        typed(&input["watching"], "watched sessions")?;
    let followed: Vec<minicode_protocol::sessions::HostSession> =
        typed(&input["followed"], "followed")?;
    let followed: std::collections::HashMap<String, minicode_protocol::sessions::HostSession> =
        followed
            .into_iter()
            .map(|session| (session.session.id.clone(), session))
            .collect();
    let listed: Vec<minicode_protocol::sessions::HostSessionSummary> =
        typed(&input["listed"], "listed")?;
    let panel = minicode_minibot_logic::rules::subagents::subagent_panel(
        &home,
        watching.as_ref(),
        &followed,
        &listed,
        main_face(input).as_ref(),
    );
    Ok((home, panel))
}

pub(super) fn minibot_subagent_panel(cases: &Value) -> Result<(), String> {
    sparse_cases(cases, &[], |input| {
        let (_, panel) = subagent_panel_of(input)?;
        let rows = |rows: &[minicode_minibot_logic::rules::subagents::SubagentRow]| {
            Value::Array(rows.iter().map(subagent_row_json).collect())
        };
        Ok(json!({
            "agents": rows(&panel.agents), "builtin": rows(&panel.builtin), "earlier": rows(&panel.earlier),
            "count": panel.count, "children": panel.children.iter().map(|row| &row.id).collect::<Vec<_>>(),
        }))
    })
}

pub(super) fn minibot_subagent_summary(cases: &Value) -> Result<(), String> {
    use minicode_minibot_logic::rules::subagents::subagent_summary;
    sparse_cases(cases, &[("output[].lead", "null")], |input| {
        let (_, panel) = subagent_panel_of(input)?;
        let every: Vec<_> = panel
            .agents
            .iter()
            .chain(&panel.builtin)
            .chain(&panel.earlier)
            .collect();
        let groups = [
            panel.agents.iter().collect::<Vec<_>>(),
            panel.builtin.iter().collect(),
            every,
        ];
        Ok(Value::Array(
            groups
                .iter()
                .map(|rows| {
                    let summary = subagent_summary(rows);
                    json!({
                        "count": summary.count, "needsYou": summary.needs_you, "working": summary.working,
                        "background": summary.background, "failed": summary.failed, "done": summary.done,
                        "attention": summary.attention, "faces": summary.faces.iter().map(|row| &row.id).collect::<Vec<_>>(),
                        "lead": summary.lead.map(|row| &row.id),
                    })
                })
                .collect(),
        ))
    })
}

pub(super) fn minibot_subagent_run_view(cases: &Value) -> Result<(), String> {
    use minicode_minibot_logic::rules::subagents::subagent_run_view;
    sparse_cases(cases, &[], |input| {
        let (home, panel) = subagent_panel_of(input)?;
        panel
            .builtin
            .iter()
            .chain(&panel.earlier)
            .filter_map(|row| subagent_run_view(&home, row).map(|view| (row, view)))
            .map(|(row, view)| {
                let controls = view.controls.as_ref().map(|controls| {
                    let target = |id: &Option<String>| id.as_ref().map(|id| json!({ "executionId": id }));
                    Ok::<Value, String>(json!({
                        "interactions": to_value(&controls.interactions)?, "stop": target(&controls.stop),
                        "steer": target(&controls.steer), "start": target(&controls.start),
                        "blocked": controls.blocked.map(|blocked| blocked.as_str()),
                    }))
                });
                Ok(json!({ "id": row.id, "view": {
                    "brief": view.brief, "steps": to_value(&view.steps)?, "result": view.result, "ending": view.ending, "refusal": view.refusal,
                    "interactions": to_value(&view.interactions)?, "controls": controls.transpose()?,
                    "actions": { "live": view.actions.live, "stop": view.actions.stop, "message": view.actions.message },
                    "runtime": { "harness": view.runtime.harness, "model": view.runtime.model, "effort": view.runtime.effort },
                }}))
            })
            .collect::<Result<Vec<_>, String>>()
            .map(Value::Array)
    })
}

pub(super) fn to_value<T: serde::Serialize>(value: &T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

pub(super) fn minibot_session_mascot(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let parents: std::collections::HashMap<String, String> =
            typed(&input["parents"], "parents")?;
        let parent_of = |id: &str| parents.get(id).cloned();
        Ok(
            match minicode_minibot_logic::rules::subagents::session_mascot(
                text_field(input, "sessionId")?,
                &parent_of,
                main_face(input).as_ref(),
            ) {
                Some(face) => {
                    json!({ "shape": face.shape, "color": face.color.map_or_else(String::new, face_hex) })
                }
                None => Value::Null,
            },
        )
    })
}

pub(super) fn minibot_archived_side_chats(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let rows: Vec<minicode_protocol::sessions::HostSessionSummary> = typed(input, "listed")?;
        Ok(json!(
            minicode_minibot_logic::rules::subagents::archived_side_chats(&rows)
                .iter()
                .map(|row| &row.id)
                .collect::<Vec<_>>()
        ))
    })
}

fn minibot_options_of(
    input: &Value,
) -> Result<minicode_minibot_logic::rules::agent_options::AgentOptions, String> {
    let settings: minicode_protocol::settings::Settings =
        typed(input.get("settings").unwrap_or(&json!({})), "settings")?;
    let catalog: minicode_protocol::sessions::HostModelCatalog =
        typed(&input["catalog"], "catalog")?;
    Ok(minicode_minibot_logic::rules::agent_options::agent_options(
        &settings, &catalog,
    ))
}

fn home_agent_json(agent: &minicode_minibot_logic::rules::agent_options::HomeAgent) -> Value {
    json!({ "harness": agent.harness, "model": agent.model, "modelSettings": agent.model_settings })
}

pub(super) fn minibot_agent_options(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let options = minibot_options_of(input)?;
        Ok(json!({
            "harnesses": options.harnesses, "favorites": to_value(&options.favorites)?, "fallbacks": to_value(&options.fallbacks)?,
            "choice": options.choice.map(|choice| json!({
                "harness": choice.harness, "model": choice.model, "modelSettings": choice.model_settings,
                "runtimeMode": to_value(&choice.runtime_mode).unwrap_or(Value::Null),
            })),
        }))
    })
}

pub(super) fn minibot_picked_agent(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let options = minibot_options_of(input)?;
        let row_harness: minicode_protocol::HarnessId =
            typed(&input["row"]["harness"], "row harness")?;
        let row_settings: Option<std::collections::BTreeMap<String, String>> =
            typed(&input["row"]["modelSettings"], "row settings")?;
        let model = minicode_protocol::sessions::AgentModel {
            id: text_field(&input["model"], "id")?.to_owned(),
            harness: typed(&input["model"]["harness"], "model harness")?,
            name: String::new(),
            native_id: None,
            provider: None,
            settings: Vec::new(),
            context_window: None,
        };
        Ok(minicode_minibot_logic::rules::agent_options::picked_agent(
            &options,
            &row_harness,
            &row_settings.unwrap_or_default(),
            &model,
        )
        .as_ref()
        .map_or(Value::Null, home_agent_json))
    })
}

pub(super) fn minibot_row_model(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let options = minibot_options_of(input)?;
        let harness: minicode_protocol::HarnessId = typed(&input["row"]["harness"], "harness")?;
        Ok(json!(
            minicode_minibot_logic::rules::agent_options::row_model(
                Some(&options),
                &harness,
                text_field(&input["row"], "model")?,
            )
            .map(|model| &model.id)
        ))
    })
}

pub(super) fn minibot_switch_question(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let asked = minicode_minibot_logic::rules::agent_options::switch_question(
            text_field(input, "harness")?,
            input["name"].as_str(),
        );
        Ok(json!({ "title": asked.title, "body": asked.body }))
    })
}

pub(super) fn minibot_side_chat_agent(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let side: Option<minicode_protocol::minibot::MinibotSideChatAgent> =
            typed(&input["profile"]["sideChatAgent"], "side chat agent")?;
        let home = &input["home"];
        let harness: minicode_protocol::HarnessId = typed(&home["harness"], "home harness")?;
        let settings: Option<std::collections::BTreeMap<String, String>> =
            typed(&home["modelSettings"], "home settings")?;
        Ok(home_agent_json(
            &minicode_minibot_logic::rules::agent_options::side_chat_agent(
                side.as_ref(),
                &harness,
                text_field(home, "model")?,
                &settings.unwrap_or_default(),
            ),
        ))
    })
}

pub(super) fn minibot_effort(cases: &Value) -> Result<(), String> {
    use minicode_minibot_logic::rules::agent_options::{
        effort_choice, effort_setting, effort_value_of,
    };
    pure_cases(cases, |input| {
        let model: minicode_protocol::sessions::AgentModel = typed(&input["model"], "model")?;
        let settings: std::collections::BTreeMap<String, String> =
            typed(&input["settings"], "settings")?;
        Ok(match effort_setting(&model) {
            Some(effort) => {
                let choice = effort_choice(effort, &settings);
                json!({
                    "id": effort.id, "value": choice.value, "shown": choice.shown, "labels": choice.labels,
                    "valueOfHigh": effort_value_of(effort, "High"), "valueOfNone": effort_value_of(effort, "Nope"),
                })
            }
            None => Value::Null,
        })
    })
}
