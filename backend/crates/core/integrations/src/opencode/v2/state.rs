use super::*;

impl State {
    pub(super) fn recovered_tool_is_stale(&self, frame: &Value) -> bool {
        let Some(phase) = frame
            .get("type")
            .and_then(Value::as_str)
            .and_then(|kind| kind.strip_prefix("session.tool."))
        else {
            return false;
        };
        let (Some(session), Some(tool)) = (
            frame.pointer("/data/sessionID").and_then(Value::as_str),
            frame.pointer("/data/id").and_then(Value::as_str),
        ) else {
            return false;
        };
        let known = self
            .tools
            .get(&format!("{session}:{tool}"))
            .and_then(|part| part.pointer("/state/status"))
            .and_then(Value::as_str);
        match known {
            None => false,
            Some("completed" | "error") => true,
            Some("running") => phase != "success" && phase != "failed",
            Some(_) => phase == "input.started",
        }
    }

    pub(super) fn map(&mut self, event: &Value) -> Vec<Value> {
        let Some(data) = event.get("data").and_then(Value::as_object) else {
            return Vec::new();
        };
        let Some(kind) = event
            .get("type")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
        else {
            return Vec::new();
        };
        let session = str_field(data, "sessionID");
        let mapped = |name: &str, properties: Map<String, Value>| {
            let mut properties = properties;
            if let Some(session) = &session {
                properties.insert("sessionID".into(), Value::String(session.clone()));
                if event
                    .pointer("/durable/aggregateID")
                    .and_then(Value::as_str)
                    == Some(session)
                    && let Some(seq) = event.pointer("/durable/seq").and_then(Value::as_u64)
                {
                    properties.insert("durableSeq".into(), Value::from(seq));
                }
            }
            json!({"type": name, "properties": properties})
        };
        match kind {
            "session.created" | "session.updated" => {
                let mut info = data.clone();
                if let Some(session) = &session {
                    info.insert("id".into(), Value::String(session.clone()));
                }
                if let Some(dir) = data
                    .get("location")
                    .and_then(|l| l.get("directory"))
                    .cloned()
                {
                    info.insert("directory".into(), dir);
                }
                return vec![mapped(
                    kind,
                    Map::from_iter([("info".into(), Value::Object(info))]),
                )];
            }
            "permission.asked" => {
                if let (Some(id), Some(owner)) = (str_field(data, "id"), &session) {
                    self.permissions.insert(
                        id,
                        Permission {
                            session: owner.clone(),
                            action: data.get("action").map(text).unwrap_or_default(),
                            resources: strings(data.get("resources")),
                            call: data
                                .get("source")
                                .and_then(|source| source.get("id"))
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                        },
                    );
                }
                let mut properties = data.clone();
                properties.insert(
                    "permission".into(),
                    data.get("action").cloned().unwrap_or(Value::Null),
                );
                properties.insert(
                    "patterns".into(),
                    data.get("resources").cloned().unwrap_or(Value::Null),
                );
                let call = data
                    .get("source")
                    .and_then(|s| s.get("id"))
                    .filter(|id| !id.is_null())
                    .map(|id| format!("{}:{}", session.clone().unwrap_or_default(), text(id)));
                properties.insert("tool".into(), json!({"callID": call}));
                return vec![mapped(kind, properties)];
            }
            "form.created" => return self.form(data.get("form")),
            _ => {}
        }
        let Some(session) = session.clone() else {
            return Vec::new();
        };
        if matches!(kind, "session.model.selected" | "session.step.started")
            && let Some(model) = data.get("model").filter(|m| m.is_object())
        {
            self.models.insert(session.clone(), model.clone());
        }
        match kind {
            "session.execution.interrupted" => {
                self.forget_session(&session);
                return vec![mapped(kind, data.clone())];
            }
            "session.execution.started" | "session.inbox.delivered" | "session.inbox.cancelled" => {
                return vec![mapped(kind, data.clone())];
            }
            "session.inbox.enqueued" => return self.subagent_finished(&session, data, mapped),
            "session.compaction.ended" => return vec![mapped("session.compacted", Map::new())],
            "session.execution.succeeded" => {
                self.forget_session(&session);
                return vec![mapped(
                    "session.status",
                    Map::from_iter([("status".into(), json!({"type": "idle"}))]),
                )];
            }
            "session.execution.failed" => {
                self.forget_session(&session);
                let error = data
                    .get("error")
                    .filter(|e| !e.is_null())
                    .cloned()
                    .unwrap_or_else(|| json!({"message": "OpenCode execution failed"}));
                return vec![mapped(
                    "session.error",
                    Map::from_iter([("error".into(), error)]),
                )];
            }
            "session.retry.scheduled" => {
                let error = data.get("error");
                let message = error
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .filter(|m| !m.is_empty())
                    .or_else(|| error.and_then(|e| e.get("type")).and_then(Value::as_str))
                    .unwrap_or("provider retry");
                let status =
                    json!({"type": "retry", "attempt": data.get("attempt"), "message": message});
                return vec![mapped(
                    "session.status",
                    Map::from_iter([("status".into(), status)]),
                )];
            }
            "session.step.ended" | "session.step.failed" => {
                let model = self.models.get(&session);
                let info = json!({
                    "id": data.get("assistantMessageID"),
                    "role": "assistant",
                    "tokens": data.get("tokens"),
                    "modelID": model.and_then(|m| m.get("id")),
                    "providerID": model.and_then(|m| m.get("providerID")),
                });
                return vec![mapped(
                    "message.updated",
                    Map::from_iter([("info".into(), info)]),
                )];
            }
            _ => {}
        }
        if let Some((part_kind, phase)) = text_phase(kind) {
            let message = data.get("assistantMessageID").map(text).unwrap_or_default();
            let ordinal = data
                .get("ordinal")
                .map(text)
                .unwrap_or_else(|| "undefined".into());
            let id = format!("{session}:{message}:{part_kind}:{ordinal}");
            let first = !self.texts.contains_key(&id);
            let shown = self.texts.entry(id.clone()).or_default();
            match data.get("text").and_then(Value::as_str) {
                Some(full) => full.clone_into(shown),
                None => shown.push_str(
                    data.get("delta")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                ),
            }
            let value = shown.clone();
            let mut part =
                json!({"id": id, "messageID": message, "type": part_kind, "text": value});
            if phase == "ended" {
                part["time"] = json!({"end": 1});
            }
            let updated = mapped(
                "message.part.updated",
                Map::from_iter([("part".into(), part)]),
            );
            if phase == "started" || first {
                return vec![
                    mapped(
                        "message.updated",
                        Map::from_iter([(
                            "info".into(),
                            json!({"id": message, "role": "assistant"}),
                        )]),
                    ),
                    updated,
                ];
            }
            return vec![updated];
        }
        if let Some(phase) = kind.strip_prefix("session.tool.") {
            return self.tool(&session, phase, data, mapped);
        }
        Vec::new()
    }

    pub(super) fn forget_session(&mut self, session: &str) {
        let prefix = format!("{session}:");
        self.texts.retain(|id, _| !id.starts_with(&prefix));
        self.tools.retain(|id, part| {
            !id.starts_with(&prefix)
                || !matches!(
                    part.pointer("/state/status").and_then(Value::as_str),
                    Some("completed" | "error")
                )
        });
    }

    pub(super) fn subagent_finished(
        &mut self,
        session: &str,
        data: &Map<String, Value>,
        mapped: impl Fn(&str, Map<String, Value>) -> Value,
    ) -> Vec<Value> {
        let Some(payload) = data
            .get("item")
            .filter(|item| item.get("type").and_then(Value::as_str) == Some("synthetic"))
            .and_then(|item| item.get("payload"))
        else {
            return Vec::new();
        };
        let metadata = payload.get("metadata");
        let field = |key: &str| metadata.and_then(|m| m.get(key)).and_then(Value::as_str);
        let (Some("subagent"), Some(child)) = (field("source"), field("childID")) else {
            return Vec::new();
        };
        let prefix = format!("{session}:");
        let found = self.tools.iter().find(|(id, part)| {
            id.starts_with(&prefix)
                && part.pointer("/state/background") == Some(&Value::Bool(true))
                && part
                    .pointer("/state/metadata/sessionID")
                    .and_then(Value::as_str)
                    == Some(child)
        });
        let Some(id) = found.map(|(id, _)| id.clone()) else {
            return Vec::new();
        };
        let Some(mut part) = self.tools.remove(&id) else {
            return Vec::new();
        };
        let result = subagent_result(
            payload
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        if let Some(state) = part.get_mut("state").and_then(Value::as_object_mut) {
            state.remove("background");
            if field("state") == Some("completed") {
                state.insert("status".into(), Value::String("completed".into()));
                state.insert("output".into(), Value::String(result));
            } else {
                state.insert("status".into(), Value::String("error".into()));
                state.insert("error".into(), Value::String(result));
            }
        }
        vec![mapped(
            "message.part.updated",
            Map::from_iter([("part".into(), part)]),
        )]
    }

    pub(super) fn form(&mut self, form: Option<&Value>) -> Vec<Value> {
        let Some(form) = form else {
            return Vec::new();
        };
        let (Some(id), Some(owner)) = (
            form.get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty()),
            form.get("sessionID")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty()),
        ) else {
            return Vec::new();
        };
        let Some(fields) = form.get("fields").and_then(Value::as_array) else {
            return Vec::new();
        };
        self.forms.insert(id.to_owned(), owner.to_owned());
        let mut properties = json!({"id": id, "sessionID": owner});
        if let Some(call) = form.pointer("/metadata/tool/id").and_then(Value::as_str) {
            properties["callID"] = Value::String(format!("{owner}:{call}"));
        }
        match form_questions(fields) {
            Ok(questions) => properties["questions"] = Value::Array(questions),
            Err(unsupported) => {
                properties["questions"] = json!([]);
                properties["unsupported"] = Value::String(unsupported);
            }
        }
        vec![json!({"type": "question.asked", "properties": properties})]
    }

    pub(super) fn tool(
        &mut self,
        session: &str,
        phase: &str,
        data: &Map<String, Value>,
        mapped: impl Fn(&str, Map<String, Value>) -> Value,
    ) -> Vec<Value> {
        let Some(native) = str_field(data, "id") else {
            return Vec::new();
        };
        let id = format!("{session}:{native}");
        let previous = self.tools.get(&id);
        let name = str_field(data, "name")
            .or_else(|| {
                previous
                    .and_then(|p| p.get("tool"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "tool".into());
        let mut state = previous
            .and_then(|p| p.get("state"))
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if let Some(input) = data.get("input").filter(|v| v.is_object()) {
            state.insert("input".into(), input.clone());
        }
        if let Some(metadata) = data.get("metadata").filter(|v| v.is_object()) {
            state.insert("metadata".into(), metadata.clone());
        }
        let status = match phase {
            "input.started" => "pending",
            "called" | "progress" => "running",
            "success" => {
                let still_running = name == "subagent"
                    && data
                        .get("metadata")
                        .and_then(|m| m.get("status"))
                        .and_then(Value::as_str)
                        == Some("running");
                state.insert(
                    "output".into(),
                    Value::String(content_text(data.get("content"))),
                );
                if still_running {
                    state.insert("background".into(), Value::Bool(true));
                    "running"
                } else {
                    "completed"
                }
            }
            "failed" => {
                let message = data
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .cloned()
                    .unwrap_or(Value::Null);
                state.insert("error".into(), message);
                "error"
            }
            _ => return Vec::new(),
        };
        state.insert("status".into(), Value::String(status.into()));
        let part = json!({"id": id, "callID": id, "type": "tool", "tool": name, "state": state});
        self.tools.insert(id, part.clone());
        vec![mapped(
            "message.part.updated",
            Map::from_iter([("part".into(), part)]),
        )]
    }
}

pub(super) fn model_ref(model: &ModelSlug, variant: Option<&str>) -> Value {
    let mut value = json!({"providerID": model.provider, "id": model.model});
    if let Some(variant) = variant {
        value["variant"] = Value::String(variant.to_owned());
    }
    value
}

pub(super) fn text_phase(kind: &str) -> Option<(&'static str, &str)> {
    let rest = kind.strip_prefix("session.")?;
    let (part, phase) = rest.split_once('.')?;
    let part = match part {
        "text" => "text",
        "reasoning" => "reasoning",
        _ => return None,
    };
    matches!(phase, "started" | "delta" | "ended").then_some((part, phase))
}

pub(super) fn form_questions(fields: &[Value]) -> Result<Vec<Value>, String> {
    let mut questions = Vec::new();
    let mut keys = HashSet::new();
    for field in fields.iter().filter(|f| f.is_object()) {
        let kind = field.get("type");
        let supported = matches!(kind.and_then(Value::as_str), Some("string" | "multiselect"));
        let hidden = field.get("hidden") == Some(&Value::Bool(true));
        let conditional = field
            .get("when")
            .and_then(Value::as_array)
            .is_some_and(|when| !when.is_empty());
        let key = field
            .get("key")
            .and_then(Value::as_str)
            .filter(|k| !k.trim().is_empty());
        let Some(key) = key.filter(|_| supported && !hidden && !conditional) else {
            let shown = kind.map_or_else(|| "undefined".to_owned(), text);
            return Err(format!(
                "OpenCode asked for an unsupported {shown} form field. The question was declined."
            ));
        };
        if !keys.insert(key) {
            return Err("OpenCode sent a duplicate form field key. Its answers object cannot represent separate answers; the question was declined.".into());
        }
        let options: Vec<Value> = field
            .get("options")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|option| {
                let value = option
                    .get("value")
                    .and_then(Value::as_str)
                    .filter(|v| !v.trim().is_empty())?;
                let label = option
                    .get("label")
                    .and_then(Value::as_str)
                    .filter(|l| !l.trim().is_empty())
                    .unwrap_or(value);
                let mut choice = json!({"id": value, "label": label});
                if let Some(description) = option.get("description").and_then(Value::as_str) {
                    choice["description"] = Value::String(description.into());
                }
                Some(choice)
            })
            .collect();
        let title = field.get("title").and_then(Value::as_str);
        let prompt = field
            .get("description")
            .and_then(Value::as_str)
            .or(title)
            .unwrap_or(key);
        let allow_custom = field.get("custom") == Some(&Value::Bool(true))
            || (kind.and_then(Value::as_str) == Some("string") && field.get("options").is_none());
        let mut question = json!({
            "id": key,
            "prompt": prompt,
            "multiSelect": kind.and_then(Value::as_str) == Some("multiselect"),
            "allowCustom": allow_custom,
            "options": options,
        });
        if let Some(title) = title {
            question["header"] = Value::String(title.into());
        }
        questions.push(question);
    }
    if questions.is_empty() {
        return Err(
            "OpenCode asked for an unsupported empty form. The question was declined.".into(),
        );
    }
    Ok(questions)
}

pub(super) fn subagent_result(text: &str) -> String {
    let body = text
        .strip_suffix("</subagent>")
        .filter(|_| text.starts_with("<subagent"))
        .and_then(|rest| rest.split_once('\n'))
        .map_or(text, |(_, body)| body);
    body.trim().to_owned()
}

pub(super) fn content_text(content: Option<&Value>) -> String {
    let texts: Vec<&str> = content
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .collect();
    texts.join("\n")
}

pub(super) fn declined_message(permission: &Permission) -> String {
    let resources = if permission.resources.is_empty() {
        String::new()
    } else {
        format!(" ({})", permission.resources.join(", "))
    };
    let body = format!(
        "The user declined the {} request{resources}. Do not retry it; continue without it or ask the user how to proceed.",
        permission.action
    );
    format!(
        "<{TAG} kind=\"message\" from=\"{TAG}\" to=\"{}\">\n{}\n</{TAG}>",
        envelope_attribute(&permission.session),
        envelope_body(&body)
    )
}

pub(super) fn str_field(map: &Map<String, Value>, key: &str) -> Option<String> {
    minicode_harness::shared::json::nonblank(map.get(key)).map(str::to_owned)
}

pub(super) fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "null".into(),
        other => other.to_string(),
    }
}

pub(super) fn reports_direct_runs(version: &str) -> bool {
    super::super::protocol::parse_version(version).is_some_and(|(_, release)| release >= [2, 3, 0])
}

pub(super) fn qualified(version: &str, ranges: &[ReleaseRange]) -> bool {
    super::super::protocol::parse_version(version)
        .filter(|(text, _)| text == version)
        .is_some_and(|(_, release)| {
            ranges
                .iter()
                .any(|(from, upto)| *from <= release && release <= *upto)
        })
}
