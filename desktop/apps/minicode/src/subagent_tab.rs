use std::collections::HashSet;
use std::rc::Rc;

use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, EventEmitter, FontWeight, IntoElement,
    ParentElement, Render, SharedString, Styled, Subscription, Task, WeakEntity, Window, div,
    prelude::*, px,
};
use minicode_app_client::rules::builtin_runs::{BuiltinRunState, builtin_runs_of};
use minicode_app_client::rules::native_agents::{
    NativeStatusKind, native_agent_status, native_agents_for_call, native_controls,
    native_interaction_label, native_interaction_request, native_run_actions,
};
use minicode_app_client::rules::requests::TurnRequest;
use minicode_app_client::rules::subagents::agent_runtime_label;
use minicode_app_client::rules::work_status::WorkStatus;
use minicode_app_client::rules::workspace_tabs::SubagentTabSource;
use minicode_connection::link::CommandError;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::sessions::{
    ApprovalDecision, Block, CommandReceipt, HostSession, NativeAgent, NativeInteraction,
    NativeMessageIntent, QuestionReply, SessionNativeAnswerParams, SessionNativeApproveParams,
    SessionNativeMessageParams, SessionNativeStopParams, SessionTopic, SessionTopicParams,
    SessionView as TopicView, SessionsNativeAgentsAnswer, SessionsNativeAgentsApprove,
    SessionsNativeAgentsMessage, SessionsNativeAgentsStop,
};
use minicode_theme::{MOTION, Theme};
use minicode_ui::code_block::CodePath;
use minicode_ui::field::{Field, FieldEvent, FieldKind};
use minicode_ui::markdown::MarkdownLook;
use minicode_ui::request_actions::{
    RequestActions, RequestActionsEvent, RequestLook, RequestVariant,
};
use minicode_ui::theme::theme;
use minicode_ui::ticker::Tickers;

use crate::activity::{live_window_height, native_ticking, native_work};
use crate::live::{LiveSession, Synced};
use crate::machine::Machine;
use crate::question_form::{QuestionForm, QuestionFormEvent, reply_without_files, upload_answer};
use crate::session_view::{SessionEvent, SessionView};
use crate::transcript::subagent_tab::{SubagentPaint, heading_id};
use crate::transcript::{OpenSubagentAction, ReplyActions, Transcript, approval_card, reply_look};
use minicode_app_client::rules::questions::QuestionAnswer;
use minicode_connection::model_catalogs::ModelCatalogs;
use minicode_ui::a11y::Named;
use minicode_ui::draft_files::DraftFile;
use minicode_ui::popover::AnchorSlot;

mod native;

use minicode_ui::type_scale::{PX_13, TextStep, TypeScaled};
pub(crate) use native::runtime_dock;
use native::{answer_params, approve_params};

const MAX_WIDTH: f32 = 896.;
const PAD_X: f32 = 24.;
const PAD_Y: f32 = 16.;
const FOOT_TOP: f32 = 8.;
const TEXT: TextStep = PX_13;
const GAP: f32 = 8.;
const DOCK_HEIGHT: f32 = 44.;
const DOCK_GAP: f32 = 10.;
const DOCK_PAD_LEFT: f32 = 14.;
const DOCK_PAD_RIGHT_STOP: f32 = 6.;
const RUNTIME_GAP: f32 = 7.;
const HARNESS_ICON: f32 = 14.;
const STOP_SQUARE: f32 = 10.;
const STOP_SQUARE_RADIUS: f32 = 2.;
const SEPARATOR: &str = " \u{b7} ";
const UNAVAILABLE: &str = "Session unavailable";
const MESSAGE_LABEL: &str = "Message subagent";
const MESSAGE_PLACEHOLDER: &str = "Message\u{2026}";
const STEER: &str = "Steer";
const SEND: &str = "Send";
const STOP: &str = "Stop";
pub(crate) const FINISHED: &str = "Finished";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenSubagent {
    pub block_id: String,
    pub agent_id: Option<String>,
    pub title: String,
}

pub fn open_subagent_action(view: WeakEntity<SessionView>) -> OpenSubagentAction {
    Rc::new(move |block_id, agent_id, title, _, cx| {
        let opened = OpenSubagent {
            block_id: block_id.to_owned(),
            agent_id: agent_id.map(str::to_owned),
            title: title.to_owned(),
        };
        let _gone = view.update(cx, |_, cx| cx.emit(SessionEvent::OpenSubagent(opened)));
    })
}

pub(crate) type OnStop = Box<dyn Fn(&mut Window, &mut App)>;

pub enum SubagentTabEvent {
    OpenFile(CodePath),
    FileActionFailed(Box<crate::files::file_actions::FileActionFailure>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Awaiting {
    operation_id: String,
    execution_id: Option<String>,
}

enum NativeShown {
    Actions(Entity<RequestActions>),
    Question(Entity<QuestionForm>),
}

struct NativeCard {
    request_id: String,
    shown: NativeShown,
    _events: Subscription,
}

pub struct SubagentTab {
    source: SubagentTabSource,
    machine: Machine,
    live: LiveSession,
    gone: bool,
    transcript: Transcript,
    message: Entity<Field>,
    pill: crate::composer::PillSlots,
    error: Option<String>,
    file_menu: Option<(
        CodePath,
        gpui::Point<gpui::Pixels>,
        Option<gpui::FocusHandle>,
    )>,
    viewing: Option<minicode_ui::viewer::Viewing>,
    viewer_focus: minicode_ui::modal::ModalFocus,
    viewer_opener: Option<gpui::FocusHandle>,
    pending: bool,
    awaiting: Option<Awaiting>,
    draft_revision: u64,
    sent: Option<(String, u64)>,
    cards: Vec<NativeCard>,
    replying: HashSet<String>,
    tickers: Tickers<String, WorkStatus>,
    ticker_wake: Option<Task<()>>,
    catalogs: Entity<ModelCatalogs>,
    trail: rows::Trail,
    _catalogs: Subscription,
    _message: Subscription,
    _release: Subscription,
    _follow: Task<()>,
}

impl EventEmitter<SubagentTabEvent> for SubagentTab {}

pub fn shown_agent<'a>(
    host: &'a HostSession,
    source: &SubagentTabSource,
) -> (Option<&'a Block>, Option<&'a NativeAgent>) {
    let session = &host.session;
    let block = session
        .blocks
        .iter()
        .map(AsRef::as_ref)
        .find(|block| block.id() == source.block_id);
    let call = match block {
        Some(Block::Tool(tool)) => tool.call_id.as_deref(),
        _ => None,
    };
    let linked = call
        .map(|call| native_agents_for_call(&session.native_agents, call))
        .unwrap_or_default();
    let native = match &source.agent_id {
        Some(agent_id) => session
            .native_agents
            .iter()
            .find(|agent| &agent.id == agent_id),
        None if linked.len() == 1 => linked.first().copied(),
        None => None,
    };
    (block, native)
}

pub fn awaiting_settled(
    agent: &NativeAgent,
    operation_id: &str,
    execution_id: Option<&str>,
) -> bool {
    agent
        .execution
        .as_ref()
        .map(|execution| execution.id.as_str())
        != execution_id
        || agent
            .last_operation
            .as_ref()
            .is_some_and(|operation| operation.operation_id == operation_id)
}

impl SubagentTab {
    pub fn new(
        source: SubagentTabSource,
        machine: Machine,
        window: &mut Window,
        cx: &mut Context<SubagentTab>,
    ) -> SubagentTab {
        let message = cx.new(|cx| {
            let mut field = Field::new(FieldKind::MultiLine, cx);
            field.set_placeholder(MESSAGE_PLACEHOLDER, cx);
            field.set_label(MESSAGE_LABEL);
            crate::composer::grow_like_the_composer(&mut field, cx);
            field
        });
        let typed = cx.subscribe_in(&message, window, |tab, _, event, _, cx| match event {
            FieldEvent::Submit => tab.submit(cx),
            FieldEvent::Changed => {
                tab.draft_revision += 1;
                cx.notify();
            }
            FieldEvent::SubmitSecondary => {}
        });
        let follow = Self::follow(source.session_id.clone(), cx);
        let catalogs = ModelCatalogs::shared(cx);
        let named = cx.observe(&catalogs, |_, _, cx| cx.notify());
        let release = cx.on_release(|tab: &mut SubagentTab, cx| {
            if let Some(viewing) = tab.viewing.take() {
                viewing.release_from_atlas(cx);
            }
            let (images, favicons) = tab.transcript.take_media_for_release();
            for decoded in images {
                decoded.release_from_atlas(cx);
            }
            for favicon in favicons {
                minicode_ui::photos::release_unused_image(favicon, cx);
            }
        });
        SubagentTab {
            source,
            machine,
            live: LiveSession::default(),
            gone: false,
            transcript: Transcript::default(),
            message,
            pill: crate::composer::PillSlots::default(),
            error: None,
            file_menu: None,
            viewing: None,
            viewer_focus: minicode_ui::modal::ModalFocus::new(cx),
            viewer_opener: None,
            pending: false,
            awaiting: None,
            draft_revision: 0,
            sent: None,
            cards: Vec::new(),
            replying: HashSet::new(),
            tickers: Tickers::new(|status| status.live, MOTION.ease, cx),
            ticker_wake: None,
            catalogs,
            trail: rows::Trail::default(),
            _catalogs: named,
            _message: typed,
            _release: release,
            _follow: follow,
        }
    }

    fn follow(session_id: String, cx: &mut Context<SubagentTab>) -> Task<()> {
        let params = SessionTopicParams {
            session_id,
            view: TopicView::Chat,
            app: None,
            window: None,
        };
        cx.spawn(async move |tab, cx| {
            loop {
                let subscribed = tab.update(cx, |tab, cx| {
                    tab.machine.subscribe::<SessionTopic>(params.clone(), cx)
                });
                let mut subscription = match subscribed {
                    Ok(Ok(subscription)) => subscription,
                    Ok(Err(_)) => {
                        let _gone = tab.update(cx, |tab, cx| tab.lost(cx));
                        return;
                    }
                    Err(_) => return,
                };
                let mut resubscribe = false;
                while let Some(step) = subscription.next().await {
                    let followed = tab.update(cx, |tab, cx| match step {
                        Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                            if tab.live.apply(data) == Synced::Resubscribe {
                                return Some(true);
                            }
                            tab.synced(cx);
                            None
                        }
                        _ => {
                            tab.lost(cx);
                            Some(false)
                        }
                    });
                    match followed {
                        Ok(None) => {}
                        Ok(Some(true)) => {
                            resubscribe = true;
                            break;
                        }
                        Ok(Some(false)) | Err(_) => return,
                    }
                }
                if !resubscribe {
                    let _gone = tab.update(cx, |tab, cx| tab.lost(cx));
                    return;
                }
            }
        })
    }

    fn lost(&mut self, cx: &mut Context<SubagentTab>) {
        self.gone = true;
        cx.notify();
    }

    fn synced(&mut self, cx: &mut Context<SubagentTab>) {
        if let Some(host) = self.live.value() {
            self.transcript.sync(host);
            self.catalogs.update(cx, |catalogs, cx| {
                catalogs.ensure_project(
                    &self.machine.machines,
                    &self.machine.id,
                    &host.project_id,
                    cx,
                )
            });
        }
        self.sync_operation(cx);
        let ticking = self.ticking();
        let wait = self.tickers.show(ticking, cx);
        self.wake_tickers(wait, cx);
        cx.notify();
    }

    fn sync_operation(&mut self, cx: &mut Context<SubagentTab>) {
        use minicode_connection::minicode_protocol::sessions::NativeAdmissionState;
        let native = self.native();
        if let Some(operation) = native
            .as_ref()
            .and_then(|agent| agent.last_operation.as_ref())
            && operation.admission == NativeAdmissionState::Accepted
            && let Some((_, revision)) = self.sent.take_if(|(id, _)| *id == operation.operation_id)
            && self.draft_revision == revision
        {
            self.message.update(cx, |field, cx| field.set_text("", cx));
        }
        if let (Some(awaiting), Some(agent)) = (&self.awaiting, &native)
            && awaiting_settled(
                agent,
                &awaiting.operation_id,
                awaiting.execution_id.as_deref(),
            )
        {
            self.awaiting = None;
            self.error = None;
        }
    }

    fn runtime_label(
        &self,
        host: &HostSession,
        model: Option<&str>,
        effort: Option<&str>,
        cx: &App,
    ) -> String {
        let catalogs = self.catalogs.read(cx);
        let models = catalogs
            .state(&self.machine.id, Some(&host.project_id))
            .and_then(|state| state.catalog.models.get(&host.session.harness))
            .map_or(&[][..], Vec::as_slice);
        agent_runtime_label(&host.session.harness, model, effort, models)
    }

    fn ticking(&self) -> Vec<(String, WorkStatus)> {
        let Some(host) = self.live.value() else {
            return Vec::new();
        };
        let mut ticking = native_ticking(&host.session.blocks, &host.session.native_agents);
        if let (None, Some(native)) = shown_agent(host, &self.source)
            && native_agent_status(native).kind == NativeStatusKind::Running
        {
            ticking.push((heading_id(native), native_work(&[])));
        }
        ticking
    }

    fn wake_tickers(&mut self, wait: Option<std::time::Duration>, cx: &mut Context<SubagentTab>) {
        self.ticker_wake = wait.map(|wait| {
            cx.spawn(async move |tab, cx| {
                cx.background_executor().timer(wait).await;
                let _gone = tab.update(cx, |tab, cx| {
                    let wait = tab.tickers.advance(cx);
                    tab.wake_tickers(wait, cx);
                    cx.notify();
                });
            })
        });
    }

    fn native(&self) -> Option<NativeAgent> {
        self.live
            .value()
            .and_then(|host| shown_agent(host, &self.source).1.cloned())
    }

    fn disabled(&self, agent: &NativeAgent) -> bool {
        self.gone
            || self.pending
            || self.awaiting.is_some()
            || native_controls(agent).blocked.is_some()
    }

    fn send<M>(
        &mut self,
        params: M::Params,
        agent: &NativeAgent,
        clears_message: bool,
        cx: &mut Context<SubagentTab>,
    ) where
        M: minicode_connection::minicode_protocol::Method<Result = CommandReceipt>,
    {
        if self.disabled(agent) {
            return;
        }
        self.pending = true;
        self.error = None;
        let execution_id = agent
            .execution
            .as_ref()
            .map(|execution| execution.id.clone());
        let submitted = clears_message.then_some(self.draft_revision);
        let request = self.machine.request::<M>(params, cx);
        cx.notify();
        cx.spawn(async move |tab, cx| {
            let outcome = request.await;
            let _gone = tab.update(cx, |tab, cx| {
                tab.pending = false;
                match outcome {
                    Ok(receipt) => {
                        tab.awaiting = Some(Awaiting {
                            operation_id: receipt.command_id,
                            execution_id,
                        });
                    }
                    Err(error) => {
                        if let CommandError::Uncertain { command_id } = &error {
                            tab.awaiting = Some(Awaiting {
                                operation_id: command_id.clone(),
                                execution_id,
                            });
                        }
                        tab.error = Some(error.to_string());
                    }
                }
                if let (Some(revision), Some(waiting)) = (submitted, &tab.awaiting) {
                    tab.sent = Some((waiting.operation_id.clone(), revision));
                }
                tab.sync_operation(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn submit(&mut self, cx: &mut Context<SubagentTab>) {
        let Some(agent) = self.native() else { return };
        let controls = native_controls(&agent);
        let (intent, execution_id) = match (&controls.steer, &controls.start) {
            (Some(steer), _) => (NativeMessageIntent::Steer, steer.clone()),
            (None, Some(start)) => (NativeMessageIntent::Start, start.clone()),
            (None, None) => return,
        };
        let text = self.message.read(cx).text().to_owned();
        if text.trim().is_empty() {
            return;
        }
        let params = SessionNativeMessageParams {
            session_id: self.source.session_id.clone(),
            agent_id: agent.id.clone(),
            intent,
            execution_id,
            text,
            app: None,
        };
        self.send::<SessionsNativeAgentsMessage>(params, &agent, true, cx);
    }

    fn stop(&mut self, cx: &mut Context<SubagentTab>) {
        let Some(agent) = self.native() else { return };
        let Some(execution_id) = native_controls(&agent).stop else {
            return;
        };
        let params = SessionNativeStopParams {
            session_id: self.source.session_id.clone(),
            agent_id: agent.id.clone(),
            execution_id,
            app: None,
        };
        self.send::<SessionsNativeAgentsStop>(params, &agent, false, cx);
    }

    fn reply(
        &mut self,
        agent_id: &str,
        interaction: &NativeInteraction,
        event: &RequestActionsEvent,
        cx: &mut Context<SubagentTab>,
    ) {
        let request_id = interaction.request_id.clone();
        if self.gone || !self.replying.insert(request_id.0.clone()) {
            return;
        }
        let session_id = self.source.session_id.clone();
        let agent_id = agent_id.to_owned();
        let execution_id = interaction.execution_id.clone();
        let request: Task<Result<CommandReceipt, CommandError>> = match event {
            RequestActionsEvent::Approve(decision) => {
                self.machine.request::<SessionsNativeAgentsApprove>(
                    approve_params(session_id, agent_id, execution_id, request_id, *decision),
                    cx,
                )
            }
            RequestActionsEvent::Answer(reply) => {
                self.machine.request::<SessionsNativeAgentsAnswer>(
                    answer_params(
                        session_id,
                        agent_id,
                        execution_id,
                        request_id,
                        reply.clone(),
                    ),
                    cx,
                )
            }
        };
        let replied = interaction.request_id.0.clone();
        self.sync_cards_pending(cx);
        cx.spawn(async move |tab, cx| {
            let outcome = request.await;
            let _gone = tab.update(cx, |tab, cx| {
                tab.replying.remove(&replied);
                if let Err(error) = outcome {
                    tab.error = Some(error.to_string());
                }
                tab.sync_cards_pending(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn question_card(
        &mut self,
        agent: &NativeAgent,
        interaction: &NativeInteraction,
        request: TurnRequest,
        window: &mut Window,
        cx: &mut Context<SubagentTab>,
    ) -> NativeCard {
        let TurnRequest::Question { question, .. } = request else {
            unreachable!("question_card is called only for a question")
        };
        let form = cx.new(|cx| {
            let mut form =
                QuestionForm::new(question, AnchorSlot::default(), AnchorSlot::default(), cx);
            form.local_files = self.machine.id == minicode_connection::machines::MachineId::local();
            form
        });
        let (agent_id, asked) = (agent.id.clone(), interaction.clone());
        let events = cx.subscribe_in(
            &form,
            window,
            move |tab, _, event, window, cx| match event {
                QuestionFormEvent::Answer(answer) => {
                    tab.answer_question(&agent_id, &asked, answer.clone(), cx)
                }
                QuestionFormEvent::OpenPhoto(gallery) => {
                    tab.open_photo(gallery.clone(), window, cx);
                }
                QuestionFormEvent::KeepOpen => {}
            },
        );
        NativeCard {
            request_id: interaction.request_id.0.clone(),
            shown: NativeShown::Question(form),
            _events: events,
        }
    }

    fn answer_question(
        &mut self,
        agent_id: &str,
        interaction: &NativeInteraction,
        answer: QuestionAnswer<DraftFile>,
        cx: &mut Context<SubagentTab>,
    ) {
        if let Some(reply) = reply_without_files(&answer) {
            self.reply(
                agent_id,
                interaction,
                &RequestActionsEvent::Answer(reply),
                cx,
            );
            return;
        }
        let request_id = interaction.request_id.0.clone();
        if self.gone || !self.replying.insert(request_id.clone()) {
            return;
        }
        self.sync_cards_pending(cx);
        let (machine, agent_id, interaction) = (
            self.machine.clone(),
            agent_id.to_owned(),
            interaction.clone(),
        );
        cx.spawn(async move |tab, cx| {
            let sent = upload_answer(machine, answer, cx).await;
            let _gone = tab.update(cx, |tab, cx| {
                tab.replying.remove(&request_id);
                match sent {
                    Ok(reply) => tab.reply(
                        &agent_id,
                        &interaction,
                        &RequestActionsEvent::Answer(reply),
                        cx,
                    ),
                    Err(error) => {
                        tab.error = Some(error);
                        tab.sync_cards_pending(cx);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn sync_cards_pending(&self, cx: &mut Context<SubagentTab>) {
        for card in &self.cards {
            let pending = self.gone || self.replying.contains(&card.request_id);
            match &card.shown {
                NativeShown::Actions(actions) => {
                    actions.update(cx, |actions, cx| actions.set_pending(pending, cx))
                }
                NativeShown::Question(form) => form.update(cx, |form, cx| {
                    form.set_pending(pending, cx);
                    form.set_disabled(pending, cx);
                }),
            }
        }
    }

    fn sync_cards(
        &mut self,
        agent: &NativeAgent,
        interactions: &[NativeInteraction],
        window: &mut Window,
        cx: &mut Context<SubagentTab>,
    ) {
        let mut kept = std::mem::take(&mut self.cards);
        for interaction in interactions {
            let Some(request) = native_interaction_request(interaction) else {
                continue;
            };
            let at = kept
                .iter()
                .position(|card| card.request_id == interaction.request_id.0);
            let card = match at {
                Some(at) => {
                    let card = kept.remove(at);
                    match (&card.shown, request) {
                        (NativeShown::Actions(actions), request) => {
                            actions.update(cx, |actions, cx| actions.set_request(request, cx))
                        }
                        (NativeShown::Question(form), TurnRequest::Question { question, .. }) => {
                            form.update(cx, |form, cx| form.set_prompt(question, cx))
                        }
                        (NativeShown::Question(_), TurnRequest::Approval(_)) => {}
                    }
                    card
                }
                None if matches!(request, TurnRequest::Question { .. }) => {
                    self.question_card(agent, interaction, request, window, cx)
                }
                None => {
                    let look = RequestLook::minicode(theme(cx), RequestVariant::Compact);
                    let actions = cx.new(|cx| RequestActions::new(request, look, window, cx));
                    let agent_id = agent.id.clone();
                    let asked = interaction.clone();
                    let events = cx.subscribe(&actions, move |tab, _, event, cx| {
                        tab.reply(&agent_id, &asked, event, cx)
                    });
                    NativeCard {
                        request_id: interaction.request_id.0.clone(),
                        shown: NativeShown::Actions(actions),
                        _events: events,
                    }
                }
            };
            self.cards.push(card);
        }
        self.sync_cards_pending(cx);
    }

    fn reply_actions(&self, cx: &mut Context<SubagentTab>) -> ReplyActions {
        let tab = cx.entity().downgrade();
        let toggled = |toggle: fn(&mut Transcript, &str, bool)| {
            let tab = tab.clone();
            Rc::new(move |id: &str, open: bool, _: &mut Window, cx: &mut App| {
                let _gone = tab.update(cx, |tab, cx| {
                    toggle(&mut tab.transcript, id, open);
                    cx.notify();
                });
            })
        };
        ReplyActions {
            open_diff: None,
            path_menu: Some(Rc::new({
                let tab = tab.clone();
                move |path, position, window, cx| {
                    let _ = tab.update(cx, |tab, cx| {
                        tab.file_menu = Some((path.clone(), position, window.focused(cx)));
                        cx.notify();
                    });
                }
            })),
            open_inline_path: Some(Rc::new({
                let tab = tab.clone();
                move |path, _, cx| {
                    let _ = tab.update(cx, |tab, cx| tab.open_inline_file(path, cx));
                }
            })),
            image: None,
            selection: None,
            copy: Rc::new(|text, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()))
            }),
            open_path: Rc::new({
                let tab = tab.clone();
                move |path, _, cx| {
                    let path = path.clone();
                    let _gone = tab.update(cx, |_, cx| cx.emit(SubagentTabEvent::OpenFile(path)));
                }
            }),
            copy_turn: Rc::new({
                let tab = tab.clone();
                move |_, text, files, _, cx| {
                    let (text, files) = (text.to_owned(), files.to_vec());
                    let _ = tab.update(cx, |tab, cx| {
                        let machine = tab.machine.clone();
                        cx.spawn(async move |tab, cx| {
                            let copied = crate::composer_files::clipboard::copy_message(
                                text, files, machine, cx,
                            )
                            .await;
                            let _ = tab.update(cx, |tab, cx| {
                                match copied {
                                    Ok(item) => cx.write_to_clipboard(item),
                                    Err(error) => tab.error = Some(error),
                                }
                                cx.notify();
                            });
                        })
                        .detach();
                    });
                }
            }),
            hover_metrics: Rc::new(|_, _, _, _| {}),
            continue_turn: None,
            toggle_phase: toggled(Transcript::toggle_phase),
            toggle_subagent: toggled(Transcript::toggle_subagent),
            toggle_row: toggled(Transcript::toggle_row),
            edit_last_turn: Rc::new(|_, _| {}),
            send_draft: None,
            remove_draft: Rc::new(|_, _, _| {}),
            toggle_note: None,
            open_session: Rc::new(|_, _, _| {}),
            open_sender: Rc::new(|_, _, _| {}),
            open_photo: Rc::new({
                let tab = tab.clone();
                move |gallery, window, cx| {
                    let _ = tab.update(cx, |tab, cx| tab.open_photo(gallery, window, cx));
                }
            }),
            play_file: Some(Rc::new({
                let tab = tab.clone();
                let machine = self.machine.clone();
                move |file, _, cx| {
                    let tab = tab.clone();
                    let failed: crate::video::Failed = Rc::new(move |reason, cx| {
                        let _ = tab.update(cx, |tab, cx| {
                            tab.error = Some(reason);
                            cx.notify();
                        });
                    });
                    crate::video::play_file(file, &machine, failed, cx);
                }
            })),
            open_subagent: None,
            open_automation: None,
            open_accounts: None,
        }
    }
}

impl Render for SubagentTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let frame = div()
            .debug_selector(|| "subagent-tab".to_owned())
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .text_step(TEXT);
        let Some(host) = self.live.value().cloned() else {
            return frame
                .when(self.gone, |frame| frame.child(self.no_longer_here(&theme)))
                .into_any_element();
        };
        let (block, native) = shown_agent(&host, &self.source);
        let (block, native) = (block.cloned(), native.cloned());
        if block.is_none() && native.is_none() {
            return frame.child(self.no_longer_here(&theme)).into_any_element();
        }
        let live = block.as_ref().is_some_and(|block| {
            builtin_runs_of(&host).iter().any(|run| {
                run.block_id.as_deref() == Some(block.id()) && run.state == BuiltinRunState::Working
            })
        });
        let model = native
            .as_ref()
            .and_then(|native| native.model.clone())
            .or_else(|| match &block {
                Some(Block::Tool(tool)) => {
                    tool.agent_run.as_ref().and_then(|run| run.model.clone())
                }
                _ => None,
            });
        let effort = native.as_ref().and_then(|native| native.effort.clone());
        let label = self.runtime_label(&host, model.as_deref(), effort.as_deref(), cx);
        let look: Rc<MarkdownLook> = reply_look(&theme, cx);
        let actions = self.reply_actions(cx);
        let native_ticked = self
            .ticking()
            .into_iter()
            .map(|(key, status)| {
                let ticked = self.tickers.ticked(&key, &status, window, cx);
                (key, ticked)
            })
            .collect();
        let paint = SubagentPaint {
            theme: &theme,
            look: &look,
            actions: &actions,
            now: cx.background_executor().now(),
            live_height: live_window_height(window.viewport_size().height),
            owner: cx.entity_id(),
            native_ticked: &native_ticked,
        };
        let heading = match (&block, &native) {
            (None, Some(native)) => Some(self.transcript.native_heading(native, &paint)),
            _ => None,
        };
        let rows = block.as_ref().and_then(|block| {
            self.transcript
                .subagent_rows(block, native.as_ref(), live, &paint)
        });
        self.trail.draw(
            rows,
            rows::Drawn {
                block,
                native: native.clone(),
                live,
                look,
                actions,
                native_ticked,
            },
        );
        let foot = match &native {
            Some(native) => self.native_actions(&theme, native, &host, &label, window, cx),
            None => runtime_dock(
                &theme,
                &host.session.harness,
                &label,
                None,
                (!live).then(|| FINISHED.to_owned()),
                self.gone,
            )
            .into_any_element(),
        };
        frame
            .child(self.render_trail(heading, cx))
            .child(
                div()
                    .flex_none()
                    .mx_auto()
                    .w_full()
                    .max_w(px(MAX_WIDTH))
                    .px(px(PAD_X))
                    .pt(px(FOOT_TOP))
                    .pb(px(PAD_Y))
                    .child(foot),
            )
            .children(self.render_file_menu(cx))
            .children(self.render_photo(window, cx))
            .into_any_element()
    }
}

#[cfg(test)]
pub(crate) mod tests;

mod files;
mod photos;
mod rows;
