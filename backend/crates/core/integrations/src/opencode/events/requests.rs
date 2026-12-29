use super::*;

impl Stream {
    fn interaction_owner(&self, session: Option<&str>) -> Option<String> {
        let owner = self.native_owner(session?)?;
        let native = self.natives.get(&owner)?;
        (self.turn.is_none() || native.key != native.call).then_some(owner)
    }

    pub(super) fn step(&mut self, call: &str, session: &str, part: &Part, out: &mut Out) {
        if part
            .message
            .as_ref()
            .is_some_and(|message| !self.roles.contains_key(message))
        {
            return;
        }
        if self.role_for(part) != Some(Role::Assistant) || !self.shows(call) {
            return;
        }
        let event = match part.kind.as_str() {
            "text" | "reasoning" => {
                let Some(text) = part
                    .text
                    .as_deref()
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                else {
                    return;
                };
                HarnessEvent::AgentStep {
                    call_id: call.to_owned(),
                    step_id: format!("{session}:{}", part.id),
                    kind: if part.kind == "reasoning" {
                        AgentStepKind::Reasoning
                    } else {
                        AgentStepKind::Message
                    },
                    text: text.to_owned(),
                    tool_kind: None,
                    status: None,
                    detail: None,
                    preview: None,
                    agent_name: None,
                    agent_type: None,
                }
            }
            "tool" => {
                let name = part.tool.clone().unwrap_or_else(|| "tool".into());
                let preview = tool_preview(part);
                let failed = part.status() == "error";
                let status = match part.status() {
                    "error" => "failed",
                    "completed" => "completed",
                    _ => "in_progress",
                };
                HarnessEvent::AgentStep {
                    call_id: call.to_owned(),
                    step_id: format!(
                        "{session}:{}",
                        part.call.clone().unwrap_or_else(|| part.id.clone())
                    ),
                    kind: AgentStepKind::Tool,
                    text: tool_title(part, preview.as_ref()),
                    tool_kind: Some(tool_kind(&name)),
                    status: Some(status.into()),
                    detail: failed.then(|| tool_detail(part)).flatten(),
                    preview,
                    agent_name: None,
                    agent_type: None,
                }
            }
            _ => return,
        };
        self.emit_row(call, event, out);
        if part.kind == "tool" && tool_kind(part.tool.as_deref().unwrap_or("tool")) == "agent" {
            self.track_subagent(call, part, out);
        }
    }

    pub(super) fn permission(&mut self, session: Option<&str>, props: &Value, out: &mut Out) {
        let Some(id) = string(props, "id").or_else(|| string(props, "requestID")) else {
            return;
        };
        if !self.requests.insert(id.clone()) {
            return;
        }
        let owner = self.interaction_owner(session);
        let (mode, native) = match &self.turn {
            Some(turn) if owner.is_none() => (turn.settings.mode, None),
            _ => match owner {
                Some(child) => (
                    self.last_settings
                        .as_ref()
                        .map_or(RuntimeMode::Supervised, |settings| settings.mode),
                    Some(child),
                ),
                None => {
                    out.replies.push((id, "reject"));
                    return;
                }
            },
        };
        let permission = string(props, "permission").unwrap_or_else(|| "tool".into());
        let patterns = strings(props.get("patterns"));
        let metadata = props
            .get("metadata")
            .filter(|m| m.is_object())
            .cloned()
            .unwrap_or_else(|| json!({}));
        let call = [
            props.pointer("/tool/callID"),
            props.get("callID"),
            props.get("toolCallId"),
            metadata.get("callID"),
            metadata.get("toolCallId"),
        ]
        .into_iter()
        .flatten()
        .find_map(Value::as_str)
        .filter(|call| !call.trim().is_empty())
        .map(str::to_owned);
        let kind = tool_kind(&permission);
        if let Some(reply) = permissions::automatic(mode) {
            out.replies.push((id, reply));
            return;
        }
        let preview = permission_preview(&permission, &patterns, &metadata);
        let fallback = permission_title(&permission, &patterns);
        let input = metadata.get("input").unwrap_or(&Value::Null);
        let literal_command = matches!(permission.as_str(), "bash" | "shell")
            .then(|| {
                call.as_deref()
                    .and_then(|call| {
                        self.parts
                            .values()
                            .find(|part| part.call.as_deref() == Some(call))
                    })
                    .and_then(|part| part.state.pointer("/input/command"))
                    .and_then(Value::as_str)
                    .or_else(|| input.get("command").and_then(Value::as_str))
                    .map(str::to_owned)
                    .or_else(|| (!patterns.is_empty()).then(|| patterns.join("\n")))
            })
            .flatten();
        let command = extract_shell_command(&[input]).or_else(|| {
            (permission == "bash")
                .then(|| patterns.first().cloned())
                .flatten()
        });
        let skill = extract_skill_name(&[input]);
        let title = compose_tool_title(ToolTitle {
            kind: Some(&kind),
            title: Some(&fallback),
            path: preview.as_ref().and_then(|p| p.path.as_deref()),
            query: preview.as_ref().and_then(|p| p.query.as_deref()),
            command: command.as_deref(),
            skill: skill.as_deref(),
            preview_kind: preview.as_ref().map(|p| p.kind),
            cwd: None,
        });
        let title = if title.is_empty() { fallback } else { title };
        let row_preview = preview.clone();
        let preview =
            minicode_harness::api::tool_preview::approval_preview(preview, literal_command.clone());
        if let Some(child) = native {
            self.native_requests.insert(
                id,
                NativeRequest {
                    child,
                    pending: Pending::Approval,
                    title,
                    command: literal_command,
                },
            );
            self.sync_native(out);
            return;
        }
        if let Some(call) = &call {
            if let Some(turn) = self.turn.as_mut() {
                turn.tools.insert(call.clone());
            }
            self.emit(
                HarnessEvent::ToolUpdated {
                    call_id: call.clone(),
                    title: Some(title.clone()),
                    kind: Some(kind.clone()),
                    status: None,
                    detail: None,
                    preview: row_preview,
                    paths: Vec::new(),
                    agent_model: None,
                },
                out,
            );
        }
        self.emit(
            HarnessEvent::ApprovalRequested {
                request_id: RequestId(id.clone()),
                title,
                kind: Some(kind),
                call_id: call,
                preview,
            },
            out,
        );
        self.pending.insert(id, Pending::Approval);
    }

    pub(super) fn question(&mut self, session: Option<&str>, props: &Value, out: &mut Out) {
        let Some(id) = string(props, "id").or_else(|| string(props, "requestID")) else {
            return;
        };
        if !self.requests.insert(id.clone()) {
            return;
        }
        if let Some(unsupported) = string(props, "unsupported") {
            out.declined.push(id);
            self.emit(
                HarnessEvent::Error {
                    message: unsupported,
                    continues: true,
                    auth_required: false,
                    unavailable: None,
                },
                out,
            );
            return;
        }
        let owner = self.interaction_owner(session);
        if self.turn.is_none() || owner.is_some() {
            match owner {
                Some(child) => {
                    let asked = questions::parse(props);
                    let title = questions::title(&asked);
                    let pending = Pending::Question(asked, string(props, "callID"));
                    self.native_requests.insert(
                        id,
                        NativeRequest {
                            child,
                            pending,
                            title,
                            command: None,
                        },
                    );
                    self.sync_native(out);
                }
                None => out.declined.push(id),
            }
            return;
        }
        let call = string(props, "callID");
        self.pending
            .insert(id.clone(), Pending::Question(questions::parse(props), call));
        self.questions.push_back(id);
        self.show_next(out);
    }

    pub(super) fn show_next(&mut self, out: &mut Out) {
        if self
            .shown
            .as_ref()
            .is_some_and(|shown| self.pending.contains_key(shown))
        {
            return;
        }
        self.questions.retain(|id| self.pending.contains_key(id));
        self.shown = self.questions.front().cloned();
        let Some(id) = self.shown.clone() else {
            return;
        };
        let Some(Pending::Question(asked, call_id)) = self.pending.get(&id).cloned() else {
            return;
        };
        self.emit(
            HarnessEvent::QuestionAsked {
                request_id: RequestId(id),
                title: Some(questions::title(&asked)),
                questions: asked,
                call_id,
                auto_resolve_at: None,
            },
            out,
        );
    }

    pub(super) fn status(&mut self, props: &Value, out: &mut Out) {
        let status = props.get("status").unwrap_or(&Value::Null);
        match string(status, "type").as_deref() {
            Some("busy" | "running") => {
                if let Some(turn) = self.turn.as_mut() {
                    turn.ended = None;
                }
            }
            Some("retry") => {
                let Some(turn) = self.turn.as_mut() else {
                    return;
                };
                turn.retrying = true;
                let message = string(status, "message").unwrap_or_else(|| "Provider retry".into());
                let text = match status.get("attempt").and_then(Value::as_u64) {
                    Some(attempt) => format!("{message} (attempt {attempt})"),
                    None => message,
                };
                self.emit(HarnessEvent::RetryUpdated { text: Some(text) }, out);
            }
            Some("idle") => {
                let ends = self.turn.as_ref().map(|turn| turn.kind);
                match ends {
                    Some(TurnKind::Prompt) => self.end(Ending::Idle, out),
                    Some(TurnKind::Compact) => self.end(Ending::Done, out),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    pub(crate) fn resolve_approval(
        &mut self,
        id: &str,
        allow: bool,
        out: &mut Out,
    ) -> Result<&'static str, String> {
        let reply = if allow { "once" } else { "reject" };
        if let Some(request) = self.native_requests.get(id) {
            if !matches!(request.pending, Pending::Approval) {
                return Err(format!("OpenCode's request {id} is a question"));
            }
            self.native_requests.remove(id);
            self.sync_native(out);
            return Ok(reply);
        }
        match self.pending.get(id) {
            Some(Pending::Approval) => {}
            Some(Pending::Question(..)) => {
                return Err(format!("OpenCode's request {id} is a question"));
            }
            None => return Err(format!("OpenCode has no pending request {id}")),
        }
        self.pending.remove(id);
        let (decision, reply) = if allow {
            (ApprovalDecision::Allow, "once")
        } else {
            (ApprovalDecision::Deny, "reject")
        };
        self.emit(
            HarnessEvent::ApprovalResolved {
                request_id: RequestId(id.to_owned()),
                decision,
            },
            out,
        );
        Ok(reply)
    }

    pub(crate) fn resolve_question(
        &mut self,
        id: &str,
        reply: &UserQuestionReply,
        out: &mut Out,
    ) -> Result<Vec<UserQuestion>, String> {
        if let Some(request) = self.native_requests.get(id) {
            let Pending::Question(asked, _) = &request.pending else {
                return Err(format!("OpenCode's request {id} is a permission request"));
            };
            let asked = asked.clone();
            self.native_requests.remove(id);
            self.sync_native(out);
            return Ok(asked);
        }
        let asked = match self.pending.get(id) {
            Some(Pending::Question(asked, _)) => asked.clone(),
            Some(Pending::Approval) => {
                return Err(format!("OpenCode's request {id} is a permission request"));
            }
            None => return Err(format!("OpenCode has no pending request {id}")),
        };
        self.pending.remove(id);
        let decision = match reply {
            UserQuestionReply::Answered { .. } => QuestionDecision::Answered,
            UserQuestionReply::Skipped => QuestionDecision::Skipped,
        };
        self.emit(
            HarnessEvent::QuestionResolved {
                request_id: RequestId(id.to_owned()),
                decision,
            },
            out,
        );
        self.show_next(out);
        Ok(asked)
    }

    pub(crate) fn refuse_waiting(&mut self, out: &mut Out) -> Vec<(String, Pending)> {
        let mut waiting: Vec<(String, Pending)> = self.pending.drain().collect();
        waiting.sort_by(|a, b| a.0.cmp(&b.0));
        for (id, pending) in &waiting {
            let request_id = RequestId(id.clone());
            let event = match pending {
                Pending::Approval => HarnessEvent::ApprovalResolved {
                    request_id,
                    decision: ApprovalDecision::Cancelled,
                },
                Pending::Question(..) => HarnessEvent::QuestionResolved {
                    request_id,
                    decision: QuestionDecision::Skipped,
                },
            };
            self.emit(event, out);
        }
        self.questions.clear();
        self.shown = None;
        waiting
    }
}
