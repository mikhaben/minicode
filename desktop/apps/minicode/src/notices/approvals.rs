use crate::{
    live::{LiveSession, Synced},
    machine::Machine,
    settings::remaining::local::Local,
};
use minicode_app_core::machine_settings::Data;
#[cfg(test)]
#[path = "approvals_tests.rs"]
mod tests;
use gpui::{
    App, Context, Entity, IntoElement, Render, Subscription, Task, Window, div, prelude::*, px,
};
use minicode_app_client::rules::requests::{TurnRequest, open_request};
use minicode_connection::minicode_protocol::{
    sessions::{
        ApprovalDecision, SessionApproveParams, SessionAttentionKind, SessionTopic,
        SessionTopicParams, SessionView, SessionsApprove,
    },
    settings::NotificationCategory,
};
use minicode_connection::{link::CommandError, minicode_client::Step};
use minicode_ui::type_scale::{PX_11, PX_12_5, TypeScaled};
use minicode_ui::{
    LucideIcon,
    notice::{NoticeRow, NoticeShell, NoticeTone},
};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

const ASYNC_ASK_LINES: usize = 3;

#[derive(Clone)]
pub struct Target {
    pub id: String,
    pub raw: String,
    pub machine: Machine,
    pub cwd: String,
    pub title: String,
    pub open_id: String,
    pub harness: minicode_connection::minicode_protocol::HarnessId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsyncAsk {
    pub id: String,
    pub cwd: String,
    pub title: String,
    pub open_id: String,
    pub harness: minicode_connection::minicode_protocol::HarnessId,
    pub kind: SessionAttentionKind,
    pub ask_title: String,
}

pub type Open = Rc<dyn Fn(&str, &str, &mut Window, &mut App)>;
pub type Focused = Rc<dyn Fn(&str, &Window, &App) -> bool>;
struct Held {
    target: Target,
    live: LiveSession,
    error: Option<String>,
    online: bool,
    _status: Subscription,
    _feed: Option<Task<()>>,
}

pub struct Approvals {
    feeds: HashMap<String, Held>,
    order: Vec<String>,
    hidden: HashSet<String>,
    occurred: HashMap<String, i64>,
    async_asks: Vec<AsyncAsk>,
    async_hidden: HashSet<String>,
    async_occurred: HashMap<String, i64>,
    pending: HashSet<String>,
    uncertain: HashMap<String, (String, ApprovalDecision)>,
    failures: HashMap<String, String>,
    data: Option<Entity<Data>>,
    focused: Focused,
    open: Open,
    _settings: Option<Subscription>,
    _local: Subscription,
}

impl Approvals {
    pub fn new(
        data: Option<Entity<Data>>,
        focused: Focused,
        open: Open,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = data
            .as_ref()
            .map(|data| cx.observe(data, |_, _, cx| cx.notify()));
        let local = cx.observe_global::<Local>(|_, cx| cx.notify());
        Self {
            feeds: HashMap::new(),
            order: Vec::new(),
            hidden: HashSet::new(),
            occurred: HashMap::new(),
            async_asks: Vec::new(),
            async_hidden: HashSet::new(),
            async_occurred: HashMap::new(),
            pending: HashSet::new(),
            uncertain: HashMap::new(),
            failures: HashMap::new(),
            data,
            focused,
            open,
            _settings: settings,
            _local: local,
        }
    }
    #[cfg(test)]
    pub fn targets(&self) -> impl Iterator<Item = &Target> {
        self.order.iter().map(|id| &self.feeds[id].target)
    }
    #[cfg(test)]
    pub fn async_asks(&self) -> &[AsyncAsk] {
        &self.async_asks
    }
    pub fn sync_async_asks(&mut self, asks: Vec<AsyncAsk>, cx: &mut Context<Self>) {
        if self.async_asks == asks {
            return;
        }
        let active: HashSet<String> = asks.iter().map(Self::async_key).collect();
        self.async_hidden.retain(|key| active.contains(key));
        self.async_occurred.retain(|key, _| active.contains(key));
        let now = super::now();
        for key in active {
            self.async_occurred.entry(key).or_insert(now);
        }
        self.async_asks = asks;
        cx.notify();
    }
    pub fn sync(&mut self, targets: Vec<Target>, cx: &mut Context<Self>) {
        if self.order.len() == targets.len()
            && self.order.iter().zip(&targets).all(|(id, target)| {
                id == &target.id
                    && self.feeds.get(id).is_some_and(|held| {
                        held.target.title == target.title
                            && held.target.cwd == target.cwd
                            && held.target.open_id == target.open_id
                            && held.target.machine.id == target.machine.id
                    })
            })
        {
            return;
        }
        let ids: HashSet<_> = targets.iter().map(|target| target.id.clone()).collect();
        self.feeds.retain(|id, _| ids.contains(id));
        self.order = targets.iter().map(|target| target.id.clone()).collect();
        for target in targets {
            let id = target.id.clone();
            if let Some(held) = self.feeds.get_mut(&id) {
                held.target = target;
            } else {
                let online = crate::settings::remaining::online(&target.machine, cx);
                let key = id.clone();
                let status = cx.observe(&target.machine.machines, move |this: &mut Self, _, cx| {
                    let Some(held) = this.feeds.get_mut(&key) else {
                        return;
                    };
                    let online = crate::settings::remaining::online(&held.target.machine, cx);
                    let reconnect = online && !held.online;
                    held.online = online;
                    if reconnect {
                        this.watch(&key, cx);
                    }
                    cx.notify();
                });
                self.feeds.insert(
                    id.clone(),
                    Held {
                        target,
                        live: LiveSession::default(),
                        error: None,
                        online,
                        _status: status,
                        _feed: None,
                    },
                );
                self.watch(&id, cx);
            }
        }
        cx.notify();
    }
    fn watch(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(held) = self.feeds.get_mut(id) else {
            return;
        };
        held.error = None;
        let feed = held.target.machine.subscribe::<SessionTopic>(
            SessionTopicParams {
                session_id: held.target.raw.clone(),
                view: SessionView::Chat,
                app: None,
                window: None,
            },
            cx,
        );
        let id = id.to_owned();
        let key = id.clone();
        let task = cx.spawn(async move |this, cx| {
            let mut feed = match feed {
                Ok(feed) => feed,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(held) = this.feeds.get_mut(&key) {
                            held.error = Some(error.to_string());
                        }
                        cx.notify();
                    });
                    return;
                }
            };
            while let Some(step) = feed.next().await {
                let followed = this.update(cx, |this, cx| this.step(&key, step, cx));
                if !matches!(followed, Ok(true)) {
                    return;
                }
            }
        });
        if let Some(held) = self.feeds.get_mut(&id) {
            held._feed = Some(task);
        }
    }
    fn step(
        &mut self,
        id: &str,
        step: Result<Step<SessionTopic>, CommandError>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(held) = self.feeds.get_mut(id) else {
            return false;
        };
        match step {
            Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                if held.live.apply(data) == Synced::Resubscribe {
                    self.watch(id, cx);
                    return false;
                }
                held.error = None;
                if let Some(request) = Self::request(held) {
                    let key = Self::key(id, &request);
                    self.occurred.entry(key).or_insert_with(super::now);
                }
            }
            Err(error) => held.error = Some(error.to_string()),
            Ok(_) => held.error = Some("The request feed ended. Open the session or retry.".into()),
        }
        cx.notify();
        true
    }
    fn request(held: &Held) -> Option<TurnRequest> {
        let value = held.live.value()?;
        if value.session.inbox_ask.is_some() {
            return None;
        }
        if let Some(question) = &value.session.pending_question {
            return Some(TurnRequest::Question {
                run_id: value.run_id.clone(),
                question: question.clone(),
            });
        }
        open_request(&value.session)
    }
    fn key(id: &str, request: &TurnRequest) -> String {
        match request {
            TurnRequest::Approval(request) => format!("{id}:approval:{}", request.request_id.0),
            TurnRequest::Question { question, .. } => {
                format!("{id}:question:{}", question.request_id.0)
            }
        }
    }
    fn async_key(ask: &AsyncAsk) -> String {
        let kind = match ask.kind {
            SessionAttentionKind::Approval => "decision",
            SessionAttentionKind::Question => "question",
            SessionAttentionKind::Unknown => "ask",
        };
        format!("{}:async-{kind}:{}", ask.id, ask.ask_title)
    }
    fn async_suppressed(cx: &App) -> bool {
        cx.try_global::<Local>()
            .is_some_and(|local| local.suppress_async_ask_notices)
    }
    pub fn visible(&self, cx: &App) -> bool {
        !self.feeds.is_empty() || (!self.async_asks.is_empty() && !Self::async_suppressed(cx))
    }
    fn render_async_ask(
        &self,
        ask: &AsyncAsk,
        key: String,
        look: &minicode_theme::Theme,
        cx: &mut Context<Self>,
    ) -> NoticeShell {
        let (title, icon) = match ask.kind {
            SessionAttentionKind::Approval => ("Async decision", LucideIcon::CircleAlert),
            SessionAttentionKind::Question | SessionAttentionKind::Unknown => {
                ("Async question", LucideIcon::CircleHelp)
            }
        };
        let text = if ask.ask_title.trim().is_empty() {
            title.to_owned()
        } else {
            ask.ask_title.clone()
        };
        let open_row = ask.clone();
        let open_button = ask.clone();
        let open_title = self.open.clone();
        let open_action = self.open.clone();
        let hide = key.clone();
        let row = NoticeRow::new(
            format!("async-ask-row-{key}"),
            minicode_ui::harness::harness_mark(&ask.harness, px(16.), look.text),
            ask.title.clone(),
        )
        .below(
            div()
                .min_w_0()
                .overflow_hidden()
                .text_step(PX_12_5)
                .line_clamp(ASYNC_ASK_LINES)
                .text_ellipsis()
                .child(text),
        )
        .on_open(move |_, window, cx| open_title(&open_row.open_id, &open_row.cwd, window, cx));
        NoticeShell::new(
            format!("async-ask-toast-{key}"),
            format!("{title}: {}", ask.title),
            title,
        )
        .tone(NoticeTone::Warn)
        .icon(icon)
        .on_dismiss(
            format!("Hide: {}", ask.title),
            false,
            cx.listener(move |this, _, _, cx| {
                this.async_hidden.insert(hide.clone());
                cx.notify();
            }),
        )
        .child(row)
        .action(
            super::button(
                format!("open-async-ask-{key}"),
                "Open session",
                true,
                false,
                cx,
            )
            .on_click(move |_, window, cx| {
                open_action(&open_button.open_id, &open_button.cwd, window, cx)
            }),
        )
    }
    fn decide(
        &mut self,
        id: &str,
        request: TurnRequest,
        decision: ApprovalDecision,
        cx: &mut Context<Self>,
    ) {
        let key = Self::key(id, &request);
        if self.pending.contains(&key) {
            return;
        }
        let Some(held) = self.feeds.get(id) else {
            return;
        };
        if !crate::settings::remaining::online(&held.target.machine, cx) {
            return;
        }
        let TurnRequest::Approval(approval) = request else {
            return;
        };
        let Some(run_id) = approval.run_id else {
            return;
        };
        let work = match self.uncertain.get(&key) {
            Some((command_id, _)) => held.target.machine.retry::<SessionsApprove>(command_id, cx),
            None => held.target.machine.request::<SessionsApprove>(
                SessionApproveParams {
                    session_id: held.target.raw.clone(),
                    run_id,
                    request_id: approval.request_id,
                    decision,
                    app: None,
                },
                cx,
            ),
        };
        self.pending.insert(key.clone());
        self.failures.remove(&key);
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.pending.remove(&key);
                match result {
                    Ok(_) => {
                        this.uncertain.remove(&key);
                        this.failures.remove(&key);
                    }
                    Err(CommandError::Uncertain { command_id }) => {
                        this.uncertain.insert(key.clone(), (command_id, decision));
                        this.failures.insert(
                            key,
                            "Uncertain: waiting for the host to confirm your request.".into(),
                        );
                    }
                    Err(error) => {
                        this.uncertain.remove(&key);
                        this.failures.insert(key, error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for Approvals {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = *minicode_ui::theme(cx);
        let settings = self
            .data
            .as_ref()
            .map(|data| data.read(cx))
            .filter(|data| data.loaded)
            .map(|data| data.values().daemon);
        let mut body = div().flex().flex_col().gap_2();
        for id in &self.order {
            let Some(held) = self.feeds.get(id) else {
                continue;
            };
            if (self.focused)(id, window, cx) {
                continue;
            }
            let request = Self::request(held);
            let Some(request) = request else {
                if let Some(error) = &held.error {
                    let target = held.target.clone();
                    let key = id.clone();
                    body = body.child(
                        NoticeShell::new(
                            format!("approval-read-{id}"),
                            "Approval read failed",
                            "Couldn’t read the request",
                        )
                        .tone(NoticeTone::Error)
                        .child(
                            NoticeRow::new(
                                format!("approval-read-row-{id}"),
                                minicode_ui::harness::harness_mark(
                                    &target.harness,
                                    px(16.),
                                    look.text,
                                ),
                                target.title.clone(),
                            )
                            .below(div().child(error.clone())),
                        )
                        .action(
                            super::button(
                                format!("approval-read-retry-{id}"),
                                "Retry",
                                false,
                                false,
                                cx,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| this.watch(&key, cx))),
                        ),
                    );
                }
                continue;
            };
            let key = Self::key(id, &request);
            if self.hidden.contains(&key) {
                continue;
            }
            let at = self.occurred.get(&key).copied().unwrap_or_else(super::now);
            if !settings.as_ref().is_some_and(|settings| {
                super::policy::allows(
                    settings,
                    &held.target.cwd,
                    NotificationCategory::AgentInput,
                    at,
                    super::now(),
                )
            }) {
                continue;
            }
            let (title, text, options, icon) = match &request {
                TurnRequest::Approval(approval) => (
                    "Approval needed",
                    approval
                        .command
                        .clone()
                        .filter(|command| !command.is_empty())
                        .unwrap_or_else(|| approval.title.clone()),
                    None,
                    LucideIcon::CircleAlert,
                ),
                TurnRequest::Question { question, .. } => (
                    "Question",
                    question
                        .questions
                        .first()
                        .map(|question| question.prompt.clone())
                        .filter(|prompt| !prompt.is_empty())
                        .unwrap_or_else(|| {
                            question
                                .title
                                .clone()
                                .filter(|title| !title.is_empty())
                                .unwrap_or_else(|| "Question".into())
                        }),
                    question.questions.first().map(|question| {
                        question
                            .options
                            .iter()
                            .map(|option| option.label.clone())
                            .collect::<Vec<_>>()
                            .join(" · ")
                    }),
                    LucideIcon::CircleHelp,
                ),
            };
            let target = held.target.clone();
            let hide = key.clone();
            let open = held.target.clone();
            let open_title = self.open.clone();
            let open_action = self.open.clone();
            let pending = self.pending.contains(&key);
            let mut below = div().child(div().text_step(PX_12_5).child(text)).children(
                options
                    .filter(|options| !options.is_empty())
                    .map(|options| div().truncate().child(options)),
            );
            if let Some(error) = self.failures.get(&key) {
                below = below.child(
                    div()
                        .text_step(PX_11)
                        .text_color(look.failed)
                        .child(error.clone()),
                );
            }
            let row = NoticeRow::new(
                format!("approval-row-{key}"),
                minicode_ui::harness::harness_mark(&target.harness, px(16.), look.text),
                target.title.clone(),
            )
            .below(below)
            .on_open(move |_, window, cx| open_title(&open.open_id, &open.cwd, window, cx));
            let mut shell = NoticeShell::new(
                format!("approval-toast-{key}"),
                format!("{title}: {}", target.title),
                title,
            )
            .tone(NoticeTone::Warn)
            .icon(icon)
            .on_dismiss(
                format!("Hide: {}", target.title),
                false,
                cx.listener(move |this, _, _, cx| {
                    this.hidden.insert(hide.clone());
                    cx.notify();
                }),
            )
            .child(row);
            if matches!(request, TurnRequest::Question { .. }) {
                shell = shell.action(
                    super::button(
                        format!("open-question-{key}"),
                        "Open session",
                        true,
                        false,
                        cx,
                    )
                    .on_click(move |_, window, cx| {
                        open_action(&target.open_id, &target.cwd, window, cx)
                    }),
                );
            } else if let Some((_, decision)) = self.uncertain.get(&key) {
                let decision = *decision;
                let id = id.clone();
                let request = request.clone();
                shell = shell.action(
                    super::button(format!("retry-approval-{key}"), "Retry", false, pending, cx)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.decide(&id, request.clone(), decision, cx)
                        })),
                );
            } else {
                for (decision, label, primary) in [
                    (ApprovalDecision::Allow, "Allow", true),
                    (ApprovalDecision::Deny, "Deny", false),
                ] {
                    let id = id.clone();
                    let request = request.clone();
                    let disabled =
                        pending || !crate::settings::remaining::online(&target.machine, cx);
                    shell = shell.action(
                        super::button(
                            format!("approve-{key}-{label}"),
                            label,
                            primary,
                            disabled,
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.decide(&id, request.clone(), decision, cx)
                        })),
                    );
                }
            }
            body = body.child(shell);
        }
        if !Self::async_suppressed(cx) {
            for ask in &self.async_asks {
                if (self.focused)(&ask.id, window, cx) {
                    continue;
                }
                let key = Self::async_key(ask);
                if self.async_hidden.contains(&key) {
                    continue;
                }
                let at = self
                    .async_occurred
                    .get(&key)
                    .copied()
                    .unwrap_or_else(super::now);
                if !settings.as_ref().is_some_and(|settings| {
                    super::policy::allows(
                        settings,
                        &ask.cwd,
                        NotificationCategory::AgentInput,
                        at,
                        super::now(),
                    )
                }) {
                    continue;
                }
                body = body.child(self.render_async_ask(ask, key, &look, cx));
            }
        }
        body
    }
}
