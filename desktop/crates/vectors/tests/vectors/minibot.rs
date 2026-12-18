use super::*;

fn js_number(value: f64) -> Value {
    if value.fract() == 0. && value.abs() < 9e15 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

pub(super) fn minibot_machines_cpu_bars(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let values: Vec<f64> = typed(input, "sample values")?;
        Ok(json!(
            minicode_minibot_logic::rules::machines::cpu_bars(&values)
                .into_iter()
                .map(|bar| bar.map_or(Value::Null, js_number))
                .collect::<Vec<_>>()
        ))
    })
}

pub(super) fn minibot_machines_meters(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let stats: minicode_protocol::monitor::MachineStats = typed(input, "machine stats")?;
        Ok(json!(
            minicode_minibot_logic::rules::machines::machine_meters(&stats)
                .into_iter()
                .map(|meter| json!({
                    "label": meter.label,
                    "foot": meter.foot,
                    "percent": meter.percent.map_or(Value::Null, js_number),
                    "tone": meter.tone.as_str(),
                }))
                .collect::<Vec<_>>()
        ))
    })
}

pub(super) fn minibot_machines_service(cases: &Value) -> Result<(), String> {
    use minicode_minibot_logic::rules::machines::{
        LocalServiceInfo, MachineNotice, machine_controls, machine_notice, machine_notice_line,
        machine_service, machine_state, machine_update_plan,
    };
    pure_cases(cases, |input| {
        let local = flag(input, "local")?;
        let info = input.get("info").map(|info| LocalServiceInfo {
            installed: info["installed"].as_bool().unwrap_or(false),
            state: info["state"]["state"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            state_detail: info["state"]["detail"].as_str().map(str::to_owned),
            candidate: info["candidate"].as_str().unwrap_or_default().to_owned(),
            detail: info["detail"].as_str().map(str::to_owned),
            installed_protocol: info["installedBuild"]["protocol"]
                .as_u64()
                .map(|value| value as u32),
            candidate_protocol: info["candidateBuild"]["protocol"]
                .as_u64()
                .map(|value| value as u32),
        });
        let service = if local {
            machine_service(info.as_ref(), input["busy"].as_str())
        } else {
            None
        };
        let notice = machine_notice(service.as_ref(), input["refusal"].as_str());
        let shown_notice = notice.as_ref().map(|notice| match notice {
            MachineNotice::UpdateReady { waiting: true } => {
                json!({ "kind": "update-ready", "waiting": true })
            }
            MachineNotice::UpdateReady { waiting: false } => json!({ "kind": "update-ready" }),
            MachineNotice::UpdateAvailable => json!({ "kind": "update-available" }),
            MachineNotice::AppOutdated => json!({ "kind": "app-outdated" }),
            MachineNotice::UpdateFailed { detail } => {
                json!({ "kind": "update-failed", "detail": detail })
            }
        });
        let runnings: [Option<minicode_protocol::backend::RunningWork>; 4] = [
            None,
            Some(typed(&json!({ "total": 0 }), "running work")?),
            Some(typed(
                &json!({ "total": 3, "kinds": { "session": 2, "terminal": 1 } }),
                "running work",
            )?),
            Some(typed(
                &json!({ "total": 1, "kinds": { "mystery": 1 } }),
                "running work",
            )?),
        ];
        Ok(json!({
            "state": machine_state(local, flag(input, "online")?, service.as_ref()),
            "controls": machine_controls(local, service.as_ref()).iter().map(|control| control.as_str()).collect::<Vec<_>>(),
            "notice": shown_notice,
            "line": notice.as_ref().map(|notice| machine_notice_line(notice, service.as_ref())),
            "plans": runnings.iter().map(|running| {
                let plan = machine_update_plan(service.as_ref(), running.as_ref());
                json!({ "force": plan.force, "confirm": plan.confirm, "stops": plan.stops })
            }).collect::<Vec<_>>(),
        }))
    })
}

pub(super) fn minibot_machines_devices(cases: &Value) -> Result<(), String> {
    use minicode_minibot_logic::rules::machines::{
        can_rename_device, device_count_label, device_groups,
    };
    pure_cases(cases, |input| {
        let devices: Vec<minicode_protocol::auth::DeviceView> = typed(input, "devices")?;
        Ok(json!({
            "groups": device_groups(&devices).iter().map(|group| json!({
                "app": group.app,
                "label": group.label,
                "devices": group.devices.iter().map(|device| device.device_id.clone()).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "count": device_count_label((!devices.is_empty()).then_some(devices.len())),
            "renamable": devices.iter().map(|device| can_rename_device(false, Some("this"), device)).collect::<Vec<_>>(),
        }))
    })
}

pub(super) fn minibot_home_state(cases: &Value) -> Result<(), String> {
    use minicode_minibot_logic::rules::home::{HomeState, home_state};
    pure_cases(cases, |input| {
        let profile: minicode_protocol::minibot::MinibotProfile = typed(input, "minibot profile")?;
        let state = home_state(&profile);
        let home = match &state {
            HomeState::Onboarding { home, .. } => home.map(|home| home.session_id.clone()),
            HomeState::Ready { home, .. } => Some(home.session_id.clone()),
            HomeState::Preparing { .. } => None,
        };
        Ok(json!({ "kind": state.kind(), "home": home }))
    })
}

pub(super) fn minibot_home_resolve_machine(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let listed: Vec<String> = typed(&input["listed"], "listed machines")?;
        Ok(json!(minicode_minibot_logic::rules::home::resolve_machine(
            input["chosen"].as_str(),
            &listed
        )))
    })
}

pub(super) fn minibot_home_keep_in_mind(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let text = input.as_str().ok_or("the input is not text")?;
        Ok(json!(
            minicode_minibot_logic::rules::home::keep_in_mind_chars(text)
        ))
    })
}

pub(super) fn minibot_home_name_problem(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let name = input.as_str().ok_or("the input is not text")?;
        Ok(json!(
            minicode_minibot_logic::rules::home::minibot_name_problem(name)
        ))
    })
}

fn routine_cases(
    cases: &Value,
    run: impl Fn(&Value) -> Result<minicode_protocol::automations::AutomationUpsert, String>,
) -> Result<(), String> {
    use minicode_protocol::automations::AutomationUpsert;
    typed_cases(
        cases,
        |output| {
            let routine: AutomationUpsert = typed(output, "routine")?;
            serde_json::to_value(routine).map_err(|error| error.to_string())
        },
        |input| serde_json::to_value(run(input)?).map_err(|error| error.to_string()),
    )
}

pub(super) fn minibot_routines_upsert(cases: &Value) -> Result<(), String> {
    use minicode_minibot_logic::rules::routines::{NewRoutine, routine_upsert};
    routine_cases(cases, |input| {
        let draft = typed(&input["draft"], "routine draft")?;
        let created = match input.get("created") {
            Some(created) => Some(NewRoutine {
                home_session_id: text_field(&created["home"], "sessionId")?.to_owned(),
                home_cwd: text_field(&created["home"], "cwd")?.to_owned(),
                harness: typed(&created["agent"]["harness"], "harness")?,
                model: text_field(&created["agent"], "model")?.to_owned(),
                model_settings: typed(&created["agent"]["modelSettings"], "model settings")?,
            }),
            None => None,
        };
        let mut next = 0;
        Ok(routine_upsert(&draft, created.as_ref(), &mut || {
            next += 1;
            format!("new-{next}")
        }))
    })
}

pub(super) fn minibot_routines_schedule_label(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let routine = typed(input, "routine")?;
        Ok(json!(
            minicode_minibot_logic::rules::routines::routine_schedule_label(
                &routine,
                ClockFormat::TwentyFourHour,
                &SystemDateText::new(Some("en-US")),
            )
        ))
    })
}

pub(super) fn minibot_routines_with_schedule(cases: &Value) -> Result<(), String> {
    use minicode_minibot_logic::rules::routines::{ScheduleChange, with_routine_schedule};
    use minicode_protocol::automations::AutomationScheduleKind;
    routine_cases(cases, |input| {
        let draft = typed(input, "routine draft")?;
        Ok(with_routine_schedule(
            &draft,
            ScheduleChange {
                kind: Some(AutomationScheduleKind::Hourly),
                minute: Some(15),
                ..ScheduleChange::default()
            },
        ))
    })
}

pub(super) fn minibot_background_stops_trace(cases: &Value) -> Result<(), String> {
    use minicode_minibot_logic::rules::background_stops::{
        BackgroundStop, CommandKind, StopDispatch,
    };
    pure_cases(cases, |input| {
        let steps = input["steps"].as_array().ok_or("steps is not a list")?;
        let mut stop = BackgroundStop::new("root", true);
        let mut next = 0;
        let mut held: Option<String> = None;
        let mut trace = Vec::new();
        for step in steps {
            let mut sent: Option<StopDispatch> = None;
            match text_field(step, "do")? {
                "projects" => stop.projects(typed(&step["ids"], "project ids")?),
                "session" => stop.session(typed(&step["value"], "session")?),
                "session-missing" => stop.session_missing(),
                "agents" => stop.agents(typed(&step["sessions"], "watched sessions")?),
                "active" => stop.active(typed(&step["sessions"], "active sessions")?),
                "active-ended" => stop.active_ended(text_field(step, "reason")?),
                "machine" => stop.machine(flag(step, "open")?),
                "settle" => {
                    if let Some(id) = held.take() {
                        stop.settle(&id, CommandKind::Accepted);
                    }
                }
                verb @ ("confirm" | "retry") => {
                    sent = if verb == "confirm" {
                        stop.confirm(|| {
                            next += 1;
                            format!("c{next}")
                        })
                    } else {
                        stop.retry()
                    };
                    if let Some(dispatch) = &sent {
                        match text_field(step, "reply")? {
                            "accepted" => stop.settle(&dispatch.command_id, CommandKind::Accepted),
                            "refused" => stop.settle(&dispatch.command_id, CommandKind::Refused),
                            "timeout" => stop.settle(&dispatch.command_id, CommandKind::Uncertain),
                            "hold" => {
                                held = Some(dispatch.command_id.clone());
                                false
                            }
                            other => return Err(format!("unknown reply {other}")),
                        };
                    }
                }
                other => return Err(format!("unknown step {other}")),
            }
            let state = stop.state();
            let sent = match sent {
                Some(dispatch) => json!({
                    "params": serde_json::to_value(&dispatch.params).map_err(|error| error.to_string())?,
                    "attempt": dispatch.command_id,
                }),
                None => Value::Null,
            };
            trace.push(json!({
                "scope": state.scope.kind(),
                "body": state.body,
                "ready": state.ready,
                "confirmable": state.confirmable,
                "command": state.command.map(CommandKind::as_str),
                "error": state.error,
                "sent": sent,
            }));
        }
        Ok(Value::Array(trace))
    })
}

pub(super) fn minibot_connector_rows(cases: &Value) -> Result<(), String> {
    use minicode_minibot_logic::rules::machine_tools::connector_rows;
    pure_cases(cases, |input| {
        let servers = typed(input, "mcp servers")?;
        Ok(Value::Array(
            connector_rows(&servers)
                .into_iter()
                .map(|row| {
                    let mut status = json!({ "label": row.status.label, "tone": row.status.tone.as_str() });
                    if let Some(detail) = row.status.detail {
                        status["detail"] = json!(detail);
                    }
                    json!({ "key": row.key, "name": row.name, "provider": row.provider, "detail": row.detail, "status": status })
                })
                .collect(),
        ))
    })
}

pub(super) fn minibot_connectors_health_note(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let servers = typed(input, "mcp servers")?;
        Ok(json!(
            minicode_minibot_logic::rules::machine_tools::connectors_health_note(&servers)
        ))
    })
}

pub(super) fn minibot_skill_rows(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let list = typed(input, "skill list")?;
        Ok(Value::Array(
            minicode_minibot_logic::rules::machine_tools::skill_rows(&list)
                .into_iter()
                .map(|row| json!({ "path": row.path, "name": row.name, "description": row.description, "harnesses": row.harnesses }))
                .collect(),
        ))
    })
}

pub(super) fn minibot_skills_cut_short(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let list = typed(input, "skill list")?;
        Ok(json!(
            minicode_minibot_logic::rules::machine_tools::skills_cut_short(&list)
        ))
    })
}

fn minibot_each_login(
    cases: &Value,
    run: impl Fn(
        &minicode_app_client::rules::accounts::ProviderLogins,
        &minicode_app_client::rules::accounts::LoginView,
        Option<&minicode_protocol::accounts::AccountsSnapshot>,
    ) -> Value,
) -> Result<(), String> {
    use minicode_app_client::rules::accounts::{LoginProvider, provider_logins_view};
    pure_cases(cases, |input| {
        let provider: LoginProvider = typed(&input["provider"], "login provider")?;
        let snapshot: Option<minicode_protocol::accounts::AccountsSnapshot> =
            typed(&input["snapshot"], "accounts snapshot")?;
        let usage: std::collections::HashMap<String, minicode_protocol::accounts::UsageReport> =
            typed(&input["usage"], "usage map")?;
        let labels: std::collections::BTreeMap<String, String> = typed(&input["labels"], "labels")?;
        let view = provider_logins_view(provider, snapshot.as_ref(), &usage, &labels);
        Ok(Value::Array(
            view.logins
                .iter()
                .map(|login| json!({ "id": login.id, "value": run(&view, login, snapshot.as_ref()) }))
                .collect(),
        ))
    })
}

fn minibot_primary_action(
    action: Option<minicode_minibot_logic::rules::accounts::AccountPrimaryAction>,
) -> Value {
    use minicode_minibot_logic::rules::accounts::AccountPrimaryAction;
    let Some(action) = action else {
        return Value::Null;
    };
    let mut shown = json!({ "kind": action.kind(), "label": action.label() });
    match &action {
        AccountPrimaryAction::Use { place_id, .. } => shown["placeId"] = json!(place_id),
        AccountPrimaryAction::Switch { login_id, .. } => shown["loginId"] = json!(login_id),
        _ => {}
    }
    shown
}

pub(super) fn minibot_accounts_primary_action(cases: &Value) -> Result<(), String> {
    use minicode_minibot_logic::rules::accounts::account_primary_action;
    minibot_each_login(cases, |view, login, snapshot| {
        json!(
            [false, true].map(|failed| minibot_primary_action(account_primary_action(
                view, login, failed, snapshot
            )))
        )
    })
}

pub(super) fn minibot_accounts_menu_actions(cases: &Value) -> Result<(), String> {
    use minicode_minibot_logic::rules::accounts::account_menu_actions;
    minibot_each_login(cases, |view, login, snapshot| {
        let menu = account_menu_actions(view, login, false, snapshot);
        let mut shown = json!({
            "primary": minibot_primary_action(menu.primary),
            "park": menu.park,
            "reset": menu.reset,
            "heldReset": minicode_app_client::rules::accounts::held_reset_reason(
                &login.place_ids,
                &login.resets,
                &view.places,
            ),
            "signIn": menu.sign_in,
            "token": menu.token,
            "forgetIssue": menu.forget_issue,
        });
        if let Some(place) = menu.place {
            shown["place"] = serde_json::to_value(place).unwrap_or(Value::Null);
        }
        shown
    })
}

pub(super) fn minibot_accounts_places(cases: &Value) -> Result<(), String> {
    use minicode_minibot_logic::rules::accounts::account_places;
    minibot_each_login(cases, |view, login, _| {
        Value::Array(
            account_places(view, login)
                .iter()
                .map(|item| json!({ "id": item.place.id, "behindToken": item.behind_token }))
                .collect(),
        )
    })
}

pub(super) fn minibot_accounts_use_confirmation(cases: &Value) -> Result<(), String> {
    use minicode_minibot_logic::rules::accounts::account_use_confirmation;
    minibot_each_login(cases, |view, login, _| {
        Value::Array(
            view.places
                .iter()
                .map(
                    |place| match account_use_confirmation(view, login, &place.id) {
                        Some(asked) => json!({ "title": asked.title, "body": asked.body }),
                        None => Value::Null,
                    },
                )
                .collect(),
        )
    })
}

pub(super) fn minibot_accounts_save_label(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let current: std::collections::BTreeMap<String, String> =
            typed(&input["current"], "labels")?;
        Ok(json!(minicode_app_client::accounts::saved_account_labels(
            &current,
            text_field(input, "loginId")?,
            text_field(input, "name")?,
        )))
    })
}
