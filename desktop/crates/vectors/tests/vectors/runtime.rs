use super::*;

pub(super) fn follow_up_send(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        if input["continue"] == json!(true) {
            return Ok(json!({ "text": CONTINUE_PROMPT }));
        }
        let busy = flag(input, "busy")?;
        let resend = flag(input, "resendEdited")?;
        let behavior = match &input["behavior"] {
            Value::Null => None,
            other => Some(typed(other, "follow-up behavior")?),
        };
        let harness = text_field(input, "harness")?
            .parse()
            .map_err(|error| format!("input.harness: {error:?}"))?;
        let place = match sent_place(busy, behavior, &harness, resend) {
            SentPlace::Transcript => "transcript",
            SentPlace::QueueFirst => "queueFirst",
            SentPlace::QueueLast => "queueLast",
        };
        Ok(json!({
            "method": follow_up_method(busy, behavior, Some(&harness), resend).as_str(),
            "place": place,
        }))
    })
}

fn edit_hold(value: &Value) -> Result<EditHold<String>, String> {
    let connection = || text_field(value, "connection").map(str::to_owned);
    match value["kind"].as_str() {
        Some("asking") => Ok(EditHold::Asking {
            connection: connection()?,
        }),
        Some("held") => Ok(EditHold::Held {
            connection: connection()?,
            seen: flag(value, "seen")?,
        }),
        Some("unheld") => Ok(EditHold::Unheld {
            elsewhere: flag(value, "elsewhere")?,
        }),
        other => Err(format!("not an edit hold: {other:?}")),
    }
}

fn shown_hold(hold: &EditHold<String>) -> Value {
    match hold {
        EditHold::Asking { connection } => json!({ "kind": "asking", "connection": connection }),
        EditHold::Held { connection, seen } => {
            json!({ "kind": "held", "connection": connection, "seen": seen })
        }
        EditHold::Unheld { elsewhere } => json!({ "kind": "unheld", "elsewhere": elsewhere }),
    }
}

pub(super) fn follow_up_edit_hold(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let hold = edit_hold(&input["hold"])?;
        let connection = text_field(input, "connection")?.to_owned();
        let next = edit_hold_now(
            &hold,
            text_field(input, "id")?,
            &connection,
            input["editingId"].as_str(),
        );
        Ok(json!({ "next": shown_hold(&next), "notice": edit_hold_notice(&next) }))
    })
}

pub(super) fn follow_up_edit_changed(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let side = |name: &str| -> Result<(String, Vec<String>), String> {
            Ok((
                text_field(&input[name], "text")?.to_owned(),
                typed(&input[name]["files"], "file list")?,
            ))
        };
        let ((before_text, before_files), (after_text, after_files)) =
            (side("before")?, side("after")?);
        Ok(json!(queued_edit_changed(
            &QueuedEdit {
                text: &before_text,
                files: &before_files
            },
            &QueuedEdit {
                text: &after_text,
                files: &after_files
            },
        )))
    })
}

pub(super) fn minibot_machines_island(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let failure = match &input["failure"] {
            Value::Null => None,
            failure => Some(Failure {
                reason: text_field(failure, "reason")?,
                message: text_field(failure, "message")?,
            }),
        };
        let local = match &input["local"] {
            Value::Null => None,
            local => Some(LocalService {
                busy: local["busy"].as_str(),
                error: local["error"].as_str(),
                running: flag(local, "running")?,
            }),
        };
        let read = IslandRead {
            failure,
            local,
            offline: flag(input, "offline")?,
            waiting: flag(input, "waiting")?,
        };
        Ok(machine_island(&read).map_or(Value::Null, |island| {
            let mut shown = json!({ "kind": island.kind.as_str(), "title": island.title });
            if let Some(detail) = island.detail {
                shown["detail"] = json!(detail);
            }
            if let Some(action) = island.action {
                shown["action"] = json!(action.label());
            }
            shown
        }))
    })
}

pub(super) fn typed<T: serde::de::DeserializeOwned>(
    value: &Value,
    what: &str,
) -> Result<T, String> {
    serde_json::from_value(value.clone()).map_err(|error| format!("not a {what}: {error}"))
}

fn shown_sync(applied: Applied) -> Result<Value, String> {
    Ok(match applied {
        Applied::Next(next) => json!({
            "kind": "apply",
            "next": serde_json::to_value(next).map_err(|error| error.to_string())?,
        }),
        Applied::Resubscribe => json!({ "kind": "resubscribe" }),
    })
}

fn sync_result(output: &Value) -> Result<Value, String> {
    match output["kind"].as_str() {
        Some("apply") => shown_sync(Applied::Next(Box::new(typed::<HostSession>(
            &output["next"],
            "host session",
        )?))),
        Some("resubscribe") => shown_sync(Applied::Resubscribe),
        other => Err(format!(
            "output.kind is not apply or resubscribe: {other:?}"
        )),
    }
}

pub(super) fn session_sync_apply(cases: &Value) -> Result<(), String> {
    typed_cases(cases, sync_result, |input| {
        let known: Option<HostSession> = typed(&input["known"], "host session or null")?;
        shown_sync(apply_session_sync(
            known.as_ref(),
            typed::<SessionSync>(&input["sync"], "session sync")?,
        ))
    })
}

pub(super) fn session_sync_trace(cases: &Value) -> Result<(), String> {
    let each = |output: &Value| {
        output
            .as_array()
            .ok_or("output is not a list of results")?
            .iter()
            .map(sync_result)
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array)
    };
    typed_cases(cases, each, |input| {
        let steps: Vec<SessionSync> = typed(&input["steps"], "list of session syncs")?;
        let mut known: Option<HostSession> = None;
        let mut results = Vec::new();
        for sync in steps {
            let applied = apply_session_sync(known.as_ref(), sync);
            if let Applied::Next(next) = &applied {
                known = Some((**next).clone());
            }
            results.push(shown_sync(applied)?);
        }
        Ok(Value::Array(results))
    })
}

pub(super) fn host_client_requests(cases: &Value) -> Result<(), String> {
    typed_cases(
        cases,
        |output| Ok(output.clone()),
        |input| {
            let steps = input["steps"].as_array().ok_or("steps is not a list")?;
            let mut requests = ClientRequests::new();
            let mut now = 0;
            let mut runs: HashMap<String, Ticket> = HashMap::new();
            let mut calls: HashMap<String, Ticket> = HashMap::new();
            let mut out = Vec::new();
            for step in steps {
                let id = step["requestId"].as_str().unwrap_or_default().to_owned();
                let kind = step["kind"].as_str().unwrap_or_default();
                let failure = || -> Result<Option<WireError>, String> {
                    step.get("error")
                        .map(|error| typed(error, "wire error"))
                        .transpose()
                };
                let mut effects = Vec::new();
                match step["do"].as_str() {
                    Some("handle") => effects = requests.handle(kind, now),
                    Some("unhandle") => requests.unhandle(kind),
                    Some("update") => {
                        effects = requests.update(
                            typed(&json!({ "requests": step["requests"] }), "pending requests")?,
                            now,
                        );
                    }
                    Some("now") => now = step["at"].as_i64().ok_or("now.at is not a number")?,
                    Some("handled") => {
                        let outcome = match failure()? {
                            Some(error) => Err(error),
                            None => Ok(step["result"].clone()),
                        };
                        if let Some(ticket) = runs.get(&id) {
                            effects.extend(requests.handled(ticket, outcome));
                        }
                    }
                    Some("responded") => {
                        let outcome = failure()?.map_or(Ok(()), Err);
                        if let Some(ticket) = calls.get(&id) {
                            effects = requests.responded(ticket, outcome, now);
                        }
                    }
                    Some("drop") => requests.dropped(),
                    Some("open") => effects = requests.opened(now),
                    other => return Err(format!("unknown step {other:?}")),
                }
                let mut shown = Vec::new();
                for effect in effects {
                    shown.push(match effect {
                    ClientRequestEffect::Run(run) => {
                        let mut value = json!({ "requestId": run.ticket.request_id, "kind": run.kind, "params": run.params });
                        if let Some(refused) = run.refused {
                            value["refused"] = serde_json::to_value(refused).map_err(|error| error.to_string())?;
                        }
                        runs.insert(run.ticket.request_id.clone(), run.ticket);
                        json!({ "run": value })
                    }
                    ClientRequestEffect::Respond(respond) => {
                        let mut value = json!({ "requestId": respond.ticket.request_id });
                        match respond.reply {
                            ClientReply::Result(result) => value["result"] = result,
                            ClientReply::Error(error) => {
                                value["error"] = serde_json::to_value(error).map_err(|error| error.to_string())?;
                            }
                        }
                        calls.insert(respond.ticket.request_id.clone(), respond.ticket);
                        json!({ "respond": value })
                    }
                });
                }
                out.push(Value::Array(shown));
            }
            Ok(Value::Array(out))
        },
    )
}

pub(super) fn editor_palette(cases: &Value) -> Result<(), String> {
    let hex = |rgb: Rgb| format!("#{:02x}{:02x}{:02x}", rgb.r, rgb.g, rgb.b);
    typed_cases(
        cases,
        |output| Ok(output.clone()),
        |_| {
            let palette = EDITOR_PALETTE;
            Ok(json!({
                "keyword": hex(palette.keyword),
                "heading": EDITOR_HEADING_TOKEN,
                "callable": hex(palette.callable),
                "string": hex(palette.string),
                "type": hex(palette.type_),
                "number": hex(palette.number),
                "comment": hex(palette.comment),
                "property": hex(palette.property),
                "meta": hex(palette.meta),
                "invalid": hex(palette.invalid),
            }))
        },
    )
}

pub(super) fn editor_languages(cases: &Value) -> Result<(), String> {
    typed_cases(
        cases,
        |output| Ok(output.clone()),
        |input| {
            let path = input["path"].as_str().ok_or("input.path is not a string")?;
            Ok(json!(
                language_for_path(path).map(EditorLanguage::codemirror_name)
            ))
        },
    )
}

pub(super) fn editor_format_limit(cases: &Value) -> Result<(), String> {
    typed_cases(
        cases,
        |output| Ok(output.clone()),
        |_| Ok(json!({ "maxFormatChars": MAX_FORMAT_CHARS })),
    )
}

pub(super) fn editor_token_corpus(cases: &Value) -> Result<(), String> {
    projected_cases(
        cases,
        |output| {
            let read_here_or_by_editor_tokens = json!({
                "file": output["file"],
                "language": output["language"],
                "runs": output["runs"],
            });
            kept_whole(output, read_here_or_by_editor_tokens)?;
            Ok(output["language"].clone())
        },
        |input| {
            let file = input["file"].as_str().ok_or("input.file is not a string")?;
            Ok(json!(
                language_for_path(file).map(EditorLanguage::codemirror_name)
            ))
        },
    )
}

pub(super) fn host_terminal_input(cases: &Value) -> Result<(), String> {
    typed_cases(
        cases,
        |output| Ok(output.clone()),
        |input| run_terminal_input_trace(&input["steps"]),
    )
}

pub(super) fn notifications_should_notify(cases: &Value) -> Result<(), String> {
    typed_cases(
        cases,
        |output| Ok(output.clone()),
        |input| {
            Ok(json!(should_notify(ShouldNotify {
                enabled: typed(&input["enabled"], "bool")?,
                permission: typed(&input["permission"], "permission")?,
                window_focused: typed(&input["windowFocused"], "bool")?,
                session_visible: typed(&input["sessionVisible"], "bool")?,
                alerts: typed(&input["alerts"], "alert toggles")?,
                kind: typed(&input["intent"]["kind"], "notification kind")?,
                category: typed(&input["intent"]["category"], "notification category")?,
            })))
        },
    )
}

pub(super) fn notifications_alert_class(cases: &Value) -> Result<(), String> {
    typed_cases(
        cases,
        |output| Ok(output.clone()),
        |input| {
            let class = alert_class(
                typed(&input["kind"], "notification kind")?,
                typed(&input["category"], "notification category")?,
            );
            serde_json::to_value(class).map_err(|error| error.to_string())
        },
    )
}

struct VectorPresenter {
    input: Value,
    calls: RefCell<Vec<Value>>,
}

impl VectorPresenter {
    fn listed(&self, field: &str, id: &str) -> bool {
        self.input[field]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|listed| listed == id))
    }
}

impl NotificationPresenter for VectorPresenter {
    fn allows(&self, subject: &Subject) -> bool {
        self.calls.borrow_mut().push(json!({ "allows": subject }));
        !self.listed("deny", &subject.project_id)
    }

    fn banner_allowed(&self, intent: &Notification) -> bool {
        self.listed("banner", &intent.id)
    }

    fn banner<'a>(
        &'a self,
        intent: &'a Notification,
        identifier: &'a str,
    ) -> futures::future::LocalBoxFuture<'a, Result<(), String>> {
        self.calls
            .borrow_mut()
            .push(json!({ "banner": identifier }));
        let failing = self.listed("failing", &intent.id);
        Box::pin(async move {
            if failing {
                Err("refused".into())
            } else {
                Ok(())
            }
        })
    }

    fn play_cue(&self, cue: Cue, subject: &Subject) -> bool {
        self.calls
            .borrow_mut()
            .push(json!({ "cue": cue, "projectId": subject.project_id }));
        self.input["cueRefused"] != json!(true)
    }
}

pub(super) fn notifications_present(cases: &Value) -> Result<(), String> {
    typed_cases(
        cases,
        |output| Ok(output.clone()),
        |input| {
            let rows: Vec<Notification> = typed(&input["batch"], "notification list")?;
            let batch: Vec<(Notification, String)> = rows
                .into_iter()
                .map(|row| {
                    let identifier = format!("id:{}", row.id);
                    (row, identifier)
                })
                .collect();
            let presenter = VectorPresenter {
                input: input.clone(),
                calls: RefCell::default(),
            };
            futures::executor::block_on(present_notifications(&batch, &presenter));
            Ok(Value::Array(presenter.calls.into_inner()))
        },
    )
}

pub(super) fn notifications_delivery(cases: &Value) -> Result<(), String> {
    typed_cases(
        cases,
        |output| Ok(output.clone()),
        |input| run_delivery_trace(&input["steps"]),
    )
}

pub(super) fn notifications_activity(cases: &Value) -> Result<(), String> {
    typed_cases(
        cases,
        |output| Ok(output.clone()),
        |input| run_activity_trace(&input["steps"]),
    )
}

pub(super) fn session_sync_list_event(cases: &Value) -> Result<(), String> {
    let expected = |output: &Value| match output["kind"].as_str() {
        Some("apply") => Ok(json!({
            "kind": "apply",
            "rows": serde_json::to_value(typed::<Vec<HostSessionSummary>>(&output["rows"], "row list")?)
                .map_err(|error| error.to_string())?,
        })),
        _ => Ok(output.clone()),
    };
    typed_cases(cases, expected, |input| {
        let mut rows: Vec<HostSessionSummary> = typed(&input["rows"], "row list")?;
        let event: SessionsListEvent = typed(&input["event"], "list event")?;
        Ok(match apply_session_list_event(&mut rows, event) {
            ListApplied::Applied => json!({
                "kind": "apply",
                "rows": serde_json::to_value(rows).map_err(|error| error.to_string())?,
            }),
            ListApplied::Resubscribe => json!({ "kind": "resubscribe" }),
        })
    })
}
