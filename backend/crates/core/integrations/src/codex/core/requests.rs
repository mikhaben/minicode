use super::*;

impl Core {
    pub(crate) fn request(&mut self, id: RpcId, method: &str, params: Value, fx: &mut Effects) {
        if !self.owns_request(method, &params) {
            fx.writes.push(Write::Error(
                id,
                METHOD_NOT_FOUND,
                format!("Request does not match the active Codex turn: {method}"),
            ));
            return;
        }
        if method == "currentTime/read" {
            let secs = now_ms().div_euclid(1000);
            fx.writes
                .push(Write::Respond(id, json!({"currentTimeAt": secs})));
            return;
        }
        if method == "item/tool/requestUserInput" {
            self.question(id, &params, fx);
            return;
        }
        let request = request_key(&id);
        let thread =
            str_field(&params, "threadId").map_or_else(|| self.thread.clone(), str::to_owned);
        let empty = Vec::new();
        let turn = self.turn.as_ref().filter(|t| !t.cancelled);
        let change_paths = str_field(&params, "itemId")
            .and_then(|item| turn?.paths.get(item))
            .unwrap_or(&empty);
        let native = turn.is_none() && thread != self.thread;
        let ctx = approvals::Context {
            runtime_mode: turn.map_or(
                if native {
                    self.runtime_mode
                } else {
                    RuntimeMode::Supervised
                },
                |t| t.runtime_mode,
            ),
            text_run: self.text_run,
            idle: turn.is_none() && !native,
            cwd: &self.cwd,
            change_paths,
        };
        match approvals::decide(method, &params, &request, &ctx) {
            Some(Decision::Respond(answer)) => fx.writes.push(Write::Respond(id, answer)),
            Some(Decision::Notify { text, response }) => {
                fx.writes.push(Write::Respond(id, response));
                self.turn_event(HarnessEvent::Status { text }, fx);
            }
            Some(Decision::Ask { kind, event }) => {
                let title = match &*event {
                    HarnessEvent::ApprovalRequested { title, .. } => title.clone(),
                    _ => String::new(),
                };
                let command = match &*event {
                    HarnessEvent::ApprovalRequested { preview, .. } => {
                        preview.as_ref().and_then(|preview| preview.command.clone())
                    }
                    _ => None,
                };
                self.approvals.push(PendingApproval {
                    request,
                    rpc: id,
                    thread,
                    turn: str_field(&params, "turnId").map(str::to_owned),
                    kind,
                    title,
                    command,
                    native,
                });
                if native {
                    self.emit_native(fx);
                } else {
                    self.turn_event(*event, fx);
                }
            }
            None => {
                fx.writes.push(Write::Error(
                    id,
                    METHOD_NOT_FOUND,
                    format!("Unsupported method: {method}"),
                ));
                self.session_event(
                    HarnessEvent::Status {
                        text: format!("Unsupported Codex request: {method}"),
                    },
                    fx,
                );
            }
        }
    }

    pub(super) fn question(&mut self, id: RpcId, params: &Value, fx: &mut Effects) {
        let thread =
            str_field(params, "threadId").map_or_else(|| self.thread.clone(), str::to_owned);
        let native = !self.running() && thread != self.thread;
        if (!self.running() && !native) || self.text_run {
            fx.writes.push(Write::Respond(id, questions::skipped()));
            return;
        }
        let asked = match questions::parse(params) {
            Ok(asked) => asked,
            Err(text) => {
                fx.writes.push(Write::Respond(id, questions::skipped()));
                self.turn_event(HarnessEvent::Status { text }, fx);
                return;
            }
        };
        self.questions.push_back(PendingQuestion {
            request: request_key(&id),
            rpc: id,
            thread,
            turn: str_field(params, "turnId").map(str::to_owned),
            call_id: str_field(params, "itemId").map(str::to_owned),
            title: questions::title(&asked),
            questions: asked,
            blocking: questions::blocking(params),
            auto_resolve: questions::auto_resolve(params),
            shown: native,
            deadline: None,
            native,
        });
        if native {
            self.emit_native(fx);
        } else {
            self.show_question(fx);
        }
    }

    pub(super) fn show_question(&mut self, fx: &mut Effects) {
        let default_bound = self.question_bound;
        let Some(question) = self
            .questions
            .iter_mut()
            .find(|q| !q.native)
            .filter(|q| !q.shown)
        else {
            return;
        };
        question.shown = true;
        let bound = question.auto_resolve.unwrap_or(default_bound);
        let auto_resolve_at = (!question.blocking).then(|| {
            question.deadline = Some(Instant::now() + bound);
            let bound_ms = i64::try_from(bound.as_millis()).unwrap_or(i64::MAX);
            now_ms().saturating_add(bound_ms)
        });
        let asked = HarnessEvent::QuestionAsked {
            request_id: question.request.clone(),
            title: Some(question.title.clone()),
            questions: question.questions.clone(),
            call_id: question.call_id.clone(),
            auto_resolve_at,
        };
        self.turn_event(asked, fx);
    }

    pub(crate) fn answer_question(
        &mut self,
        request: &RequestId,
        reply: &UserQuestionReply,
    ) -> Result<(RpcId, Value), HarnessError> {
        if self.exited {
            return Err(HarnessError::Closed);
        }
        if self.approvals.iter().any(|a| a.request == *request) {
            return Err(HarnessError::Protocol {
                message: format!(
                    "Codex's request {} is a permission request, not a question",
                    request.0
                ),
            });
        }
        let at = self
            .questions
            .iter()
            .position(|q| q.shown && q.request == *request);
        let Some(question) = at.and_then(|at| self.questions.remove(at)) else {
            return Err(HarnessError::Protocol {
                message: format!("Codex has no open question {}", request.0),
            });
        };
        let response = questions::response(&question.questions, reply);
        let decision = match reply {
            UserQuestionReply::Answered { .. } => QuestionDecision::Answered,
            UserQuestionReply::Skipped => QuestionDecision::Skipped,
        };
        let mut fx = Effects::default();
        if question.native {
            self.emit_native(&mut fx);
        } else {
            self.turn_event(
                HarnessEvent::QuestionResolved {
                    request_id: request.clone(),
                    decision,
                },
                &mut fx,
            );
            self.show_question(&mut fx);
        }
        self.keep(fx.out);
        Ok((question.rpc, response))
    }

    pub(crate) fn keep_open(&mut self, request: &RequestId) -> Result<(), HarnessError> {
        let Some(question) = self
            .questions
            .iter_mut()
            .find(|q| q.shown && q.request == *request)
        else {
            return Err(HarnessError::Protocol {
                message: format!("Codex has no open question {}", request.0),
            });
        };
        if question.deadline.take().is_some() {
            self.post(HarnessEvent::QuestionUpdated {
                request_id: request.clone(),
                auto_resolve_at: None,
            });
        }
        Ok(())
    }

    pub(crate) fn answer_approval(
        &mut self,
        request: &RequestId,
        allow: bool,
    ) -> Result<(RpcId, Value), HarnessError> {
        if self.exited {
            return Err(HarnessError::Closed);
        }
        let Some(at) = self.approvals.iter().position(|a| a.request == *request) else {
            let message = if self.questions.iter().any(|q| q.request == *request) {
                format!(
                    "Codex's request {} is a question, not a permission request",
                    request.0
                )
            } else {
                format!("Codex has no pending request {}", request.0)
            };
            return Err(HarnessError::Protocol { message });
        };
        let pending = self.approvals.remove(at);
        if pending.native {
            let mut fx = Effects::default();
            self.emit_native(&mut fx);
            self.keep(fx.out);
        } else {
            self.post(HarnessEvent::ApprovalResolved {
                request_id: pending.request,
                decision: if allow {
                    ApprovalDecision::Allow
                } else {
                    ApprovalDecision::Deny
                },
            });
        }
        Ok((pending.rpc, approvals::response(&pending.kind, allow)))
    }

    pub(super) fn resolved(&mut self, params: &Value, fx: &mut Effects) {
        let Some(thread) = str_field(params, "threadId") else {
            return;
        };
        let Some(rpc) = params.get("requestId").and_then(rpc_id) else {
            return;
        };
        if let Some(at) = self
            .approvals
            .iter()
            .position(|p| p.rpc == rpc && p.thread == thread)
        {
            let approval = self.approvals.remove(at);
            if approval.native {
                self.emit_native(fx);
            } else {
                self.turn_event(
                    HarnessEvent::ApprovalResolved {
                        request_id: approval.request,
                        decision: ApprovalDecision::Cancelled,
                    },
                    fx,
                );
            }
            return;
        }
        let Some(at) = self
            .questions
            .iter()
            .position(|q| q.rpc == rpc && q.thread == thread)
        else {
            return;
        };
        let Some(question) = self.questions.remove(at) else {
            return;
        };
        if question.native {
            self.emit_native(fx);
        } else if question.shown {
            self.turn_event(
                HarnessEvent::QuestionResolved {
                    request_id: question.request,
                    decision: QuestionDecision::Cancelled,
                },
                fx,
            );
            self.show_question(fx);
        }
    }
}
