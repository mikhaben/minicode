use super::*;
use minicode_app_client::rules::follow_up::can_steer;
use minicode_app_client::rules::model_availability::{
    Decision, Failure, Input, Selection, failed_first_start, model_auth_required,
    resolve_model_availability,
};
use minicode_app_client::rules::new_chat::HARNESS_ORDER;
use minicode_app_client::rules::requests::running_turn_harness;
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::model_catalogs::ModelCatalogs;

impl Live {
    pub fn busy(&self) -> bool {
        self.home.as_ref().is_some_and(|home| home.session.busy)
    }

    fn behavior(&self) -> Option<FollowUpBehavior> {
        match &self.follow_up {
            FollowUp::Known(behavior) => Some(*behavior),
            FollowUp::Reading | FollowUp::Unavailable(_) => None,
        }
    }

    fn turn_harness(&self) -> Option<&HarnessId> {
        let home = self.home.as_ref()?;
        Some(running_turn_harness(home).unwrap_or(&home.session.harness))
    }

    pub fn send_method(&self) -> FollowUpMethod {
        follow_up_method(self.busy(), self.behavior(), self.turn_harness(), false)
    }

    pub fn follow_up_notice(&self) -> Option<&str> {
        if !self.busy()
            || self.behavior().is_some()
            || self
                .turn_harness()
                .is_some_and(|harness| !can_steer(harness))
        {
            return None;
        }
        Some(match &self.follow_up {
            FollowUp::Unavailable(message) => message.as_str(),
            FollowUp::Reading | FollowUp::Known(_) => "Reading machine follow-up setting…",
        })
    }

    pub fn can_send(&self) -> bool {
        self.home_id().is_some()
            && self.follow_up_notice().is_none()
            && !self.sending.as_ref().is_some_and(|sending| {
                matches!(
                    sending.outcome,
                    Outcome::Pending | Outcome::Uncertain { .. }
                )
            })
    }

    pub(crate) fn model_failure(&self, cx: &gpui::App) -> Option<Failure> {
        if !matches!(self.status, Status::Open { .. }) {
            return None;
        }
        let home = self.home.as_ref()?;
        let (_, machine) = self.machine()?;
        let state = ModelCatalogs::read_shared(cx)?.state(&machine, Some(&home.project_id))?;
        let harness = home.session.harness;
        let mut facts = Input::from_state(state, Selection::Bound { harness });
        if (state.catalog.errors.contains_key(&harness)
            || !state.catalog.models.contains_key(&harness))
            && model_auth_required(&home.session.blocks, harness)
        {
            facts.auth_required.push(harness);
            facts.sign_in = ["claude", "codex", "antigravity"]
                .map(HarnessId::new)
                .into();
        }
        match resolve_model_availability(&facts).selection {
            Decision::Blocked { failure } => Some(failure),
            _ => None,
        }
    }

    pub(crate) fn read_models(&mut self, refresh: bool, cx: &mut gpui::App) {
        let (Some((machines, id)), Some(home)) = (self.machine(), self.home.as_ref()) else {
            return;
        };
        let project = home.project_id.clone();
        let harness = home.session.harness;
        let refusal = failed_first_start(&home.session.blocks)
            .filter(|id| self.first_refusal.as_deref() != Some(id))
            .filter(|_| matches!(self.status, Status::Open { .. }));
        let refresh = refresh || refusal.is_some();
        if let Some(id) = refusal {
            self.first_refusal = Some(id.to_owned());
        }
        ModelCatalogs::shared(cx).update(cx, |catalogs, cx| {
            catalogs.load(
                &machines,
                &id,
                Some(project),
                if refresh {
                    std::slice::from_ref(&harness)
                } else {
                    &HARNESS_ORDER
                },
                refresh,
                cx,
            );
        });
    }

    pub fn send(&mut self, text: String, cx: &mut Context<Live>) -> Option<String> {
        self.send_with(text, Vec::new(), cx)
    }

    pub fn send_with(
        &mut self,
        text: String,
        attachments: Vec<Attachment>,
        cx: &mut Context<Live>,
    ) -> Option<String> {
        if !self.can_send() || self.model_failure(cx).is_some() {
            return None;
        }
        let session_id = self.home_id()?.to_owned();
        let send_id = uuid::Uuid::new_v4().to_string();
        if !matches!(self.status, Status::Open { .. })
            || self.resyncing
            || self.checking
            || self.home.is_none()
        {
            if !matches!(
                self.status,
                Status::Connecting | Status::Reconnecting { .. } | Status::Open { .. }
            ) {
                return None;
            }
            self.waiting_send = Some(WaitingSend {
                environment: self.environment()?.to_owned(),
                session_id,
                seen: self
                    .home
                    .as_ref()
                    .map(|home| (home.run_id.clone(), home.status)),
                attachments,
            });
        } else {
            self.command(
                Command::Send {
                    send_id: send_id.clone(),
                    method: self.send_method(),
                    session_id,
                    text: text.clone(),
                    attachments,
                },
                cx,
            );
        }
        self.sending = Some(Sending {
            send_id: send_id.clone(),
            text,
            outcome: Outcome::Pending,
        });
        self.failure = None;
        cx.notify();
        Some(send_id)
    }

    pub fn waiting_message(&self) -> Option<&str> {
        self.waiting_send.as_ref()?;
        self.sending.as_ref().map(|send| send.text.as_str())
    }

    pub(super) fn refuse_waiting_send(&mut self, reason: &str) {
        if self.waiting_send.take().is_some()
            && let Some(send) = &mut self.sending
        {
            send.outcome = Outcome::Refused(reason.to_owned());
        }
    }

    pub(super) fn flush_waiting_send(&mut self, cx: &mut Context<Live>) {
        let Some(waiting) = &self.waiting_send else {
            return;
        };
        if matches!(self.status, Status::Failed { .. } | Status::Unconfigured)
            || self.environment() != Some(waiting.environment.as_str())
            || self.home_id() != Some(waiting.session_id.as_str())
            || self.ended.is_some()
        {
            self.refuse_waiting_send("Conversation unavailable. Your draft is saved.");
            return;
        }
        if self.resyncing || self.checking || !matches!(self.status, Status::Open { .. }) {
            return;
        }
        let Some(home) = &self.home else { return };
        if home.archived
            || home.session.id != waiting.session_id
            || waiting
                .seen
                .as_ref()
                .is_some_and(|(run, status)| *run != home.run_id || *status != home.status)
        {
            self.refuse_waiting_send("The conversation changed. Check your draft before sending.");
            return;
        }
        if self.follow_up_notice().is_some() {
            if let FollowUp::Unavailable(reason) = self.follow_up.clone() {
                self.refuse_waiting_send(&reason);
            }
            return;
        }
        let waiting = self.waiting_send.take().expect("waiting message");
        let sending = self.sending.as_ref().expect("pending message");
        self.command(
            Command::Send {
                send_id: sending.send_id.clone(),
                method: self.send_method(),
                session_id: waiting.session_id,
                text: sending.text.clone(),
                attachments: waiting.attachments,
            },
            cx,
        );
    }

    pub fn resending(&self) -> bool {
        [&self.sending, &self.retrying].into_iter().any(|slot| {
            slot.as_ref().is_some_and(|sending| {
                matches!(
                    sending.outcome,
                    Outcome::Pending | Outcome::Uncertain { .. }
                )
            })
        })
    }

    pub fn resend(&mut self, text: String, attachments: Vec<Attachment>, cx: &mut Context<Live>) {
        if self.resending() {
            return;
        }
        let Some(session_id) = self.home_id().map(str::to_owned) else {
            return;
        };
        let send_id = uuid::Uuid::new_v4().to_string();
        self.command(
            Command::Send {
                send_id: send_id.clone(),
                method: FollowUpMethod::Send,
                session_id,
                text: text.clone(),
                attachments,
            },
            cx,
        );
        self.retrying = Some(Sending {
            send_id,
            text,
            outcome: Outcome::Pending,
        });
        self.failure = None;
        cx.notify();
    }

    pub fn load_image(&mut self, blob_id: &str, size: u64, cx: &mut Context<Live>) {
        if self.images.contains_key(blob_id) {
            return;
        }
        self.images.insert(blob_id.to_owned(), ImageLoad::Loading);
        #[cfg(test)]
        gpui::frame_stats::count("image reads started");
        let command = Command::ReadBlob {
            blob_id: blob_id.to_owned(),
            size,
        };
        self.command(command, cx);
    }

    pub fn mark_seen(&mut self, cx: &mut Context<Live>) {
        let Some(home) = &self.home else { return };
        let command = Command::MarkSeen {
            project_id: home.project_id.clone(),
            session_id: home.session.id.clone(),
        };
        self.command(command, cx);
    }

    pub fn retry(&mut self, cx: &mut Context<Live>) {
        let Some(sending) = self.sending.as_mut() else {
            return;
        };
        let Outcome::Uncertain { command_id, method } = &sending.outcome else {
            return;
        };
        let command = Command::Retry {
            send_id: sending.send_id.clone(),
            method: *method,
            command_id: command_id.clone(),
        };
        sending.outcome = Outcome::Pending;
        self.command(command, cx);
        cx.notify();
    }

    pub fn stop(&mut self, cx: &mut Context<Live>) {
        let Some(home) = &self.home else { return };
        let command = Command::Cancel {
            session_id: home.session.id.clone(),
            run_id: home.run_id.clone(),
        };
        self.forget_settled(STOP);
        self.queue_command(STOP.to_owned(), command, cx);
    }

    pub fn retry_resend(&mut self, cx: &mut Context<Live>) {
        let Some(retrying) = self.retrying.as_mut() else {
            return;
        };
        let Outcome::Uncertain { command_id, method } = &retrying.outcome else {
            return;
        };
        let command = Command::Retry {
            send_id: retrying.send_id.clone(),
            method: *method,
            command_id: command_id.clone(),
        };
        retrying.outcome = Outcome::Pending;
        self.command(command, cx);
        cx.notify();
    }

    fn forget_settled(&mut self, key: &str) {
        if !self.requests.get(key).is_some_and(|outcome| {
            matches!(
                outcome,
                RequestOutcome::Pending | RequestOutcome::Uncertain { .. }
            )
        }) {
            self.requests.remove(key);
        }
    }

    pub fn reopen(&mut self, cx: &mut Context<Live>) {
        self.ended = None;
        self.follow_home(cx);
        cx.notify();
    }

    pub fn reconnect(&mut self, cx: &mut Context<Live>) {
        let now = self.now_ms(cx);
        if let Some(grace) = &mut self.grace
            && grace.restart(now)
        {
            self.arm_deadline(cx);
            cx.notify();
        }
        self.command(Command::Reconnect, cx);
    }

    pub fn open_request(&self) -> Option<TurnRequest> {
        open_request(&self.home.as_ref()?.session)
    }

    pub fn active_run(&self) -> Option<&str> {
        active_run(self.home.as_ref()?)
    }

    fn request_command(
        &mut self,
        request_id: &str,
        command: impl FnOnce(String, String) -> Command,
        cx: &mut Context<Live>,
    ) {
        if self
            .requests
            .get(request_id)
            .is_some_and(RequestOutcome::holds)
        {
            return;
        }
        let Some(home) = &self.home else { return };
        let Some(run_id) = home.run_id.clone() else {
            return;
        };
        let command = command(home.session.id.clone(), run_id);
        self.requests
            .insert(request_id.to_owned(), RequestOutcome::Pending);
        self.command(command, cx);
        cx.notify();
    }

    pub fn approve(
        &mut self,
        request_id: &str,
        decision: ApprovalDecision,
        cx: &mut Context<Live>,
    ) {
        let request = request_id.to_owned();
        self.request_command(
            request_id,
            |session_id, run_id| Command::Approve {
                session_id,
                run_id,
                request_id: request,
                decision,
            },
            cx,
        );
    }

    pub fn answer(&mut self, request_id: &str, reply: QuestionReply, cx: &mut Context<Live>) {
        let request = request_id.to_owned();
        self.request_command(
            request_id,
            |session_id, run_id| Command::Answer {
                session_id,
                run_id,
                request_id: request,
                reply,
            },
            cx,
        );
    }

    fn queue_command(&mut self, key: String, command: Command, cx: &mut Context<Live>) {
        if self.requests.get(&key).is_some_and(RequestOutcome::holds) {
            return;
        }
        self.requests.insert(key, RequestOutcome::Pending);
        self.command(command, cx);
        cx.notify();
    }

    pub fn discard_queued(&mut self, queue_id: &str, cx: &mut Context<Live>) {
        let Some(home) = &self.home else { return };
        let command = Command::QueueRemove {
            session_id: home.session.id.clone(),
            queue_id: queue_id.to_owned(),
        };
        self.queue_command(queue_key(queue_id), command, cx);
    }

    pub fn resume_queue(&mut self, cx: &mut Context<Live>) {
        let Some(home) = &self.home else { return };
        let command = Command::QueueResume {
            session_id: home.session.id.clone(),
        };
        self.queue_command(QUEUE_RESUME.to_owned(), command, cx);
    }

    pub fn update_usage_limit(&mut self, change: LimitChange, cx: &mut Context<Live>) {
        let Some(home) = &self.home else { return };
        let command = Command::UsageLimit {
            session_id: home.session.id.clone(),
            change,
        };
        self.forget_settled(USAGE_LIMIT);
        self.queue_command(USAGE_LIMIT.to_owned(), command, cx);
    }

    pub fn archive(&mut self, stop_working: bool, cx: &mut Context<Live>) {
        let Some(home) = &self.home else { return };
        let command = Command::Archive {
            project_id: home.project_id.clone(),
            session_id: home.session.id.clone(),
            stop_working,
        };
        self.forget_settled(ARCHIVE);
        self.queue_command(ARCHIVE.to_owned(), command, cx);
    }

    pub fn retry_request(&mut self, request_id: &str, cx: &mut Context<Live>) {
        let Some(RequestOutcome::Uncertain { command_id, method }) = self.requests.get(request_id)
        else {
            return;
        };
        let command = Command::RetryRequest {
            request_id: request_id.to_owned(),
            method: *method,
            command_id: command_id.clone(),
        };
        self.requests
            .insert(request_id.to_owned(), RequestOutcome::Pending);
        self.command(command, cx);
        cx.notify();
    }
}
