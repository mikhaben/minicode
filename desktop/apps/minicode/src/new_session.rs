use std::collections::BTreeMap;
use std::rc::Rc;

use futures::StreamExt;
use futures::channel::mpsc::unbounded;
use futures::channel::oneshot;
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, InteractiveElement, IntoElement, ParentElement,
    Render, Styled, Subscription, Task, Window, div, px,
};
use minicode_app_client::rules::catalog::HARNESSES;
use minicode_app_client::rules::model_availability::{
    Decision, EffectiveModel, Failure, Input as AvailabilityInput, Preference, new_model_selection,
    resolve_model_availability,
};
use minicode_app_client::rules::new_chat::NewChatChoice;
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::backend::{BackendDescribe, NoParams};
use minicode_connection::minicode_protocol::sessions::{
    AgentModeSetting, Attachment, HostModelCatalog, ProjectsOpen, ProjectsOpenParams, RuntimeMode,
    SessionCreateParams, SessionDraftParams, SessionMessage, SessionSendParams, SessionsCreate,
};
use minicode_connection::minicode_protocol::settings::{
    LastUsedModel, ModelDefaults, SettingChange, SettingKey, SettingsGet, SettingsGetParams,
};
use minicode_connection::model_catalogs::ModelCatalogs;
use minicode_theme::Theme;
use minicode_ui::theme::theme;

use crate::composer::{Composer, ComposerEvent, DRAFT_FAILED};
use crate::drafts::{Draft, DraftStart};
use crate::machine::Machine;
use crate::overview::{CONTROLS_RIGHT, CONTROLS_TOP, Counts, overview_button};
use crate::project_picker::{PickerLook, PickerProject, ProjectPicker, ProjectPickerEvent};
use crate::quick_composer::workspace::{
    QuickWorkspace, SendFailure, prepare_draft_launch, prepare_launch, save_draft,
};
use crate::session_notice::{DISMISS, Notice, NoticeAction, session_notice};
use crate::session_view::empty_column;
use minicode_app_core::problem::problem;
use minicode_connection::minicode_protocol::worktrees::Worktree;

#[path = "new_session/worktree.rs"]
mod worktree;
use worktree::Kept;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NewSessionEvent {
    Created {
        session_id: String,
        project_id: String,
        held: Option<String>,
        start: DraftStart,
        auto_worktree: Option<String>,
    },
    PickProject(String),
    OpenProject(minicode_connection::machines::MachineId),
    PickMachine(String),
    SendNotice(crate::composer_files::SendNotice),
    MachineAction(
        Option<String>,
        minicode_app_client::rules::machine_status::BannerAction,
    ),
    OpenWorktreeSettings,
    StartChanged,
    ToggleOverview,
}

enum Step {
    Kept(Kept),
    New(Option<Task<Result<String, String>>>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum First {
    Send,
    Draft,
    Open,
}

pub const NOT_READY: &str = "The new chat is still loading its models";
pub const STOPPED: &str = "The new chat closed before its session was created";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    pub choice: NewChatChoice,
    pub access: RuntimeMode,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Choice {
    Loading,
    Retargeting(Start),
    Ready(Start),
    NoCli(Vec<Failure>),
    Failed(String),
}

pub fn start_from(
    defaults: &ModelDefaults,
    last_used: &LastUsedModel,
    hidden: &[HarnessId],
    catalog: &HostModelCatalog,
    pending: Vec<HarnessId>,
) -> Option<Start> {
    let decision = resolve_model_availability(&AvailabilityInput {
        catalog: catalog.clone(),
        pending,
        hidden: hidden.to_vec(),
        default_ids: defaults.default_models.clone(),
        selection: new_model_selection(defaults, last_used, &[]),
        ..Default::default()
    });
    match decision.selection {
        Decision::Chosen { effective, .. } => Some(effective.into()),
        _ => None,
    }
}

impl From<EffectiveModel> for Start {
    fn from(model: EffectiveModel) -> Self {
        Self {
            choice: NewChatChoice {
                harness: model.harness,
                model: model.model,
                model_settings: model.model_settings,
            },
            access: model.runtime_mode,
        }
    }
}

impl From<&Start> for Preference {
    fn from(start: &Start) -> Self {
        Self {
            harness: start.choice.harness,
            model: Some(start.choice.model.clone()),
            model_settings: start.choice.model_settings.clone(),
            runtime_mode: Some(start.access),
        }
    }
}

#[path = "new_session/start.rs"]
mod start;
pub use start::load_start;
pub(crate) use start::{StartResolution, load_start_with_picks};

pub struct NewSession {
    machine: Machine,
    project_id: Option<String>,
    cwd: String,
    work_in: Option<String>,
    worktree_check: Option<crate::quick_composer::workspace::WorktreeCheck>,
    composer: Entity<Composer>,
    choice: Choice,
    automatic: Option<start::DraftDefaults>,
    picks: Vec<Start>,
    creating: bool,
    pub(crate) first_prompt_sent: bool,
    pub(crate) folder_id: Option<String>,
    created: Option<Kept>,
    undo_ms: Option<u32>,
    error: Option<String>,
    opening: Option<(Worktree, oneshot::Sender<Result<(), String>>)>,
    overview_open: bool,
    drop_light: Entity<minicode_ui::drop_light::DropLight>,
    _loading: Task<()>,
    _creating: Option<Task<()>>,
    picker: Entity<ProjectPicker>,
    _composer: Subscription,
    _picker: Subscription,
    _catalog: Subscription,
    _machine: Subscription,
}

impl EventEmitter<NewSessionEvent> for NewSession {}

impl NewSession {
    pub fn new(
        machine: Machine,
        _machine_name: String,
        project_id: Option<String>,
        cwd: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let opener = cx.weak_entity();
        let composer = cx.new(|cx| {
            let mut composer = Composer::new(None, false, machine.clone(), cx);
            composer.host_file_drops();
            composer.select_draft_worktrees_with(Rc::new(move |tree: Worktree, cx: &mut App| {
                opener
                    .update(cx, |session, cx| session.open_in_worktree(tree, cx))
                    .unwrap_or_else(|_| Task::ready(Err(STOPPED.to_owned())))
            }));
            composer
        });
        let events = cx.subscribe(
            &composer,
            |session, _, event: &ComposerEvent, cx| match event {
                ComposerEvent::Send {
                    text, attachments, ..
                } => session.create(text.clone(), attachments.clone(), First::Send, cx),
                ComposerEvent::SendNotice(notice) => {
                    cx.emit(NewSessionEvent::SendNotice(notice.clone()))
                }
                ComposerEvent::SaveDraft { text, attachments } => {
                    session.create(text.clone(), attachments.clone(), First::Draft, cx)
                }
                ComposerEvent::DraftStart(choice, access) => {
                    session.pick_start(choice.clone(), *access, cx)
                }
                ComposerEvent::PickMachine { environment_id, .. } => {
                    cx.emit(NewSessionEvent::PickMachine(environment_id.clone()))
                }
                ComposerEvent::MachineAction { env, action } => {
                    cx.emit(NewSessionEvent::MachineAction(env.clone(), *action))
                }
                ComposerEvent::OpenWorktreeSettings => {
                    cx.emit(NewSessionEvent::OpenWorktreeSettings)
                }
                _ => {}
            },
        );
        let picker = cx.new(|cx| {
            let mut picker = ProjectPicker::new(cwd.clone(), cx);
            picker.set_look(PickerLook::Segment, false);
            picker.offer_new_project(true);
            picker.name_any_folder();
            picker
        });
        let picked = cx.subscribe(
            &picker,
            |session, _, event: &ProjectPickerEvent, cx| match event {
                ProjectPickerEvent::Selected(path) => {
                    cx.emit(NewSessionEvent::PickProject(path.clone()))
                }
                ProjectPickerEvent::OpenProject => {
                    cx.emit(NewSessionEvent::OpenProject(session.machine.id.clone()))
                }
                ProjectPickerEvent::All => {}
            },
        );
        composer.update(cx, |composer, cx| {
            composer.set_project_picker(Some(picker.clone()), cx)
        });
        let catalogs = ModelCatalogs::shared(cx);
        let catalog = cx.observe(&catalogs, |session: &mut Self, _, cx| {
            session.sync_default(cx)
        });
        let machine_status = cx.observe(&machine.machines, |session: &mut Self, _, cx| {
            session.machine_changed(cx)
        });
        let mut session = Self {
            machine,
            project_id,
            cwd,
            work_in: None,
            worktree_check: None,
            composer,
            choice: Choice::Loading,
            automatic: None,
            picks: Vec::new(),
            creating: false,
            first_prompt_sent: false,
            folder_id: None,
            created: None,
            undo_ms: None,
            error: None,
            opening: None,
            overview_open: false,
            drop_light: crate::composer::file_drop::new(cx),
            picker,
            _loading: Task::ready(()),
            _creating: None,
            _composer: events,
            _picker: picked,
            _catalog: catalog,
            _machine: machine_status,
        };
        session.load(cx);
        session
    }

    fn set_choice(&mut self, choice: Choice, cx: &mut Context<Self>) {
        let ready = matches!(choice, Choice::Ready(_));
        let start = match &choice {
            Choice::Ready(start) => Some(start.clone()),
            _ => None,
        };
        let keep_controls = matches!(choice, Choice::Retargeting(_));
        let harness = match &choice {
            Choice::Ready(start) | Choice::Retargeting(start) => start.choice.harness.to_string(),
            _ => String::new(),
        };
        self.choice = choice;
        let (project_id, cwd) = (self.project_id.clone(), self.cwd.clone());
        self.composer.update(cx, |composer, cx| {
            composer.set_send_disabled(!ready, cx);
            if let Some(start) = &start {
                composer.follow_start(project_id.clone(), &start.choice, start.access, cx);
            } else if !keep_controls {
                composer.clear_draft_model(cx);
            }
            composer.follow_draft(project_id, cwd, harness, cx);
        });
        cx.emit(NewSessionEvent::StartChanged);
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.seed_project(None, cx);
    }

    pub fn set_projects(&mut self, projects: Vec<PickerProject>, cx: &mut Context<Self>) {
        self.picker
            .update(cx, |picker, cx| picker.set_projects(projects, cx));
    }

    pub fn retarget(&mut self, project_id: String, cwd: String, cx: &mut Context<Self>) {
        if self.creating || self.project_id.as_ref() == Some(&project_id) {
            return;
        }
        if self.created.is_some() {
            self.error = Some("Retry the pending draft before changing its project.".into());
            cx.notify();
            return;
        }
        self.work_in = None;
        self.project_id = Some(project_id);
        self.cwd = cwd.clone();
        self.picker
            .update(cx, |picker, cx| picker.set_cwd(cwd, None, cx));
        self.refresh_project(cx);
    }

    pub(crate) fn can_retarget_project(&self) -> bool {
        !self.creating && self.created.is_none()
    }

    pub(crate) fn preferred_start(&self) -> Option<&Start> {
        self.picks.first()
    }

    pub(crate) fn model_picks(&self) -> &[Start] {
        &self.picks
    }

    pub(crate) fn restore_model_picks(&mut self, picks: Vec<Start>, cx: &mut Context<Self>) {
        self.picks = picks;
        self.sync_default(cx);
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.creating
    }

    fn pick_start(&mut self, choice: NewChatChoice, access: RuntimeMode, cx: &mut Context<Self>) {
        let start = Start { choice, access };
        self.remember_pick(start, cx);
    }

    pub fn set_undo_ms(&mut self, undo_ms: Option<u32>) {
        self.undo_ms = undo_ms;
    }

    pub fn restore_start(&mut self, start: DraftStart, cx: &mut Context<Self>) {
        self.composer
            .update(cx, |composer, cx| composer.restore_draft_start(start, cx));
    }

    pub fn restore(&mut self, draft: Draft, cx: &mut Context<Self>) {
        if let Some(path) = self.work_in.clone()
            && self.admit_worktree(&path, cx).is_err()
        {
            return;
        }
        self.composer
            .update(cx, |composer, cx| composer.restore_draft(draft, cx));
    }

    pub(crate) fn resume_draft(
        &mut self,
        created: crate::quick_composer::launch::CreatedDraft,
        refused: crate::quick_composer::launch::RefusedLaunch,
        cx: &mut Context<Self>,
    ) {
        self.created = Some(Kept {
            session_id: created.session_id,
            project_id: crate::scope::unscoped(&refused.project.id).1,
            draft: created.preparation,
        });
        self.error = refused.error;
        self.work_in = refused
            .workspace
            .tree
            .as_ref()
            .map(|tree| tree.path.clone());
        self.composer.update(cx, |composer, cx| {
            composer.set_text(&refused.text, cx);
            composer.add(refused.files, cx);
            composer.restore_workspace_choice(refused.workspace, cx);
        });
        cx.notify();
    }

    pub(crate) fn resume_launch(
        &mut self,
        refused: crate::quick_composer::launch::RefusedLaunch,
        cx: &mut Context<Self>,
    ) {
        self.seed_project(None, cx);
        self.restore_model_picks(refused.picks, cx);
        self.composer.update(cx, |composer, cx| {
            composer.set_text(&refused.text, cx);
            composer.add(refused.files, cx);
            composer.restore_workspace_choice(refused.workspace, cx);
            if let Some(error) = refused.error {
                composer.show_notice(error, cx);
            }
        });
        cx.notify();
    }

    pub fn picker(&self) -> &Entity<ProjectPicker> {
        &self.picker
    }

    pub fn composer(&self) -> &Entity<Composer> {
        &self.composer
    }

    pub fn objectives(&self, cx: &gpui::App) -> Vec<String> {
        self.composer.read(cx).draft_start().objectives
    }

    pub fn set_objectives(&mut self, objectives: Vec<String>, cx: &mut Context<Self>) {
        let start = DraftStart {
            objectives,
            ..self.composer.read(cx).draft_start()
        };
        self.composer
            .update(cx, |composer, cx| composer.restore_draft_start(start, cx));
        cx.notify();
    }

    pub fn set_overview_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.overview_open != open {
            self.overview_open = open;
            cx.notify();
        }
    }

    fn render_overview_button(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let toggle = cx.weak_entity();
        let counts = Counts {
            objectives: self.objectives(cx).len(),
            ..Counts::default()
        };
        overview_button(
            theme,
            self.overview_open,
            &counts,
            minicode_app_client::rules::agent_tree::ActiveAgentCounts::default(),
            Rc::new(move |_, cx| {
                let _ = toggle.update(cx, |_, cx| cx.emit(NewSessionEvent::ToggleOverview));
            }),
            cx,
        )
    }

    pub fn cwd(&self) -> &str {
        &self.cwd
    }

    pub fn start(&self) -> Option<&Start> {
        match &self.choice {
            Choice::Ready(start) => Some(start),
            _ => None,
        }
    }

    pub(crate) fn displayed_start(&self) -> Option<&Start> {
        match &self.choice {
            Choice::Ready(start) | Choice::Retargeting(start) => Some(start),
            _ => None,
        }
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn create(
        &mut self,
        text: String,
        attachments: Vec<Attachment>,
        first: First,
        cx: &mut Context<Self>,
    ) {
        let Choice::Ready(start) = &self.choice else {
            return;
        };
        if self.creating
            || self
                .catalog(cx)
                .is_some_and(|catalog| catalog.error(&start.choice.harness).is_some())
        {
            return;
        }
        let mut params = SessionCreateParams {
            project_id: self.project_id.clone().unwrap_or_default(),
            harness: start.choice.harness,
            model: start.choice.model.clone(),
            model_settings: start.choice.model_settings.clone(),
            runtime_mode: start.access,
            initial_message: (first == First::Send).then(|| SessionMessage {
                text: text.clone(),
                attachments: attachments.clone(),
                presentation: self.composer.read(cx).note_presentation(),
                undo_ms: self.undo_ms,
            }),
            presentation: self.composer.read(cx).session_presentation(),
            worktree_cwd: None,
            auto_worktree_branch: None,
            agent_mode: self
                .composer
                .read(cx)
                .operator_on()
                .then_some(AgentModeSetting::Operator),
            objectives: self.composer.read(cx).new_chat_objectives(),
            attributes: BTreeMap::new(),
            fallback_disabled: false,
            fallback_models: Vec::new(),
            app: None,
        };
        let held = first == First::Send && self.undo_ms.is_some();
        let start = self.composer.read(cx).draft_start();
        let presentation = self.composer.read(cx).note_presentation();
        let step = match self.created.clone() {
            Some(kept) => Step::Kept(kept),
            None => Step::New(self.project_id.is_none().then(|| self.open_project(cx))),
        };
        let machine = self.machine.clone();
        let check = self.worktree_check.clone();
        let (workspace, opened) = match self.opening.take() {
            Some((tree, opened)) => (
                QuickWorkspace {
                    tree: Some(tree),
                    ..QuickWorkspace::default()
                },
                Some(opened),
            ),
            None => (
                self.composer
                    .read(cx)
                    .draft_workspace(cx)
                    .unwrap_or_default(),
                None,
            ),
        };
        let cwd = self.cwd.clone();
        let workspace_preparation = self.composer.read(cx).workspace_preparation();
        let work_in = self.work_in.clone().filter(|_| {
            workspace.tree.is_none()
                && workspace.mode
                    != minicode_connection::minicode_protocol::sessions::WorkspaceMode::Worktree
        });
        let tapped = cx.background_executor().now();
        self.creating = true;
        self.error = None;
        self._creating = Some(cx.spawn(async move |session, cx| {
            let (kept, command_id, auto_worktree) = match step {
                Step::Kept(kept) => (kept, None, None),
                Step::New(project) => {
                    let created = async {
                        if let Some(project) = project {
                            params.project_id = project.await?;
                        }
                        let project_id = params.project_id.clone();
                        let launch = cx
                            .update(|cx| {
                                let prepare = if first == First::Send {
                                    prepare_launch
                                } else {
                                    prepare_draft_launch
                                };
                                prepare(
                                    machine.clone(),
                                    project_id.clone(),
                                    cwd.clone(),
                                    workspace.clone(),
                                    cx,
                                )
                            })
                            .await?;
                        if launch.auto_worktree_branch.is_some()
                            && let Some(message) = &mut params.initial_message
                        {
                            let spent = cx.background_executor().now().duration_since(tapped);
                            let spent = u32::try_from(spent.as_millis()).unwrap_or(u32::MAX);
                            message.undo_ms = message
                                .undo_ms
                                .map(|undo_ms| undo_ms.saturating_sub(spent).max(1));
                        }
                        let auto_worktree = launch
                            .auto_worktree_branch
                            .as_ref()
                            .and(launch.worktree_cwd.clone());
                        params.worktree_cwd = launch.worktree_cwd.or(work_in.clone());
                        params.auto_worktree_branch = launch.auto_worktree_branch;
                        cx.update(|cx| {
                            crate::quick_composer::workspace::check_worktree(
                                &machine,
                                check.as_ref(),
                                params.worktree_cwd.as_deref().unwrap_or(&cwd),
                                cx,
                            )
                        })?;
                        let receipt = cx
                            .update(|cx| machine.request::<SessionsCreate>(params, cx))
                            .await
                            .map_err(SendFailure::Command)?;
                        Ok::<_, SendFailure>((project_id, receipt, auto_worktree))
                    }
                    .await;
                    match created {
                        Ok((project_id, receipt, auto_worktree)) => (
                            Kept {
                                session_id: receipt.session_id,
                                project_id,
                                draft: Default::default(),
                            },
                            Some(receipt.command_id),
                            auto_worktree,
                        ),
                        Err(error) => {
                            let _ = session.update(cx, |session, cx| {
                                session.creating = false;
                                match opened {
                                    Some(opened) => {
                                        let _ = opened.send(Err(error.into_message()));
                                    }
                                    None => session.report_send_failure(first, error, cx),
                                }
                                cx.notify();
                            });
                            return;
                        }
                    }
                }
            };
            let session_id = kept.session_id.clone();
            if first == First::Send {
                let granted = cx.update(|cx| {
                    crate::automations::grant_mentioned(&machine, &session_id, &text, cx)
                });
                if let Err(problem) = granted.await {
                    let _gone = session.update(cx, |session, cx| {
                        session.error = Some(problem);
                        cx.notify();
                    });
                }
            }
            let admission = check.clone().map(|check| {
                (
                    check,
                    work_in
                        .clone()
                        .unwrap_or_else(|| workspace.checkout(&cwd).to_owned()),
                )
            });
            let allowed = if matches!(
                (first, command_id.is_some()),
                (First::Draft, _) | (First::Send, false)
            ) {
                cx.update(|cx| {
                    crate::quick_composer::workspace::check_worktree(
                        &machine,
                        check.as_ref(),
                        work_in
                            .as_deref()
                            .unwrap_or_else(|| workspace.checkout(&cwd)),
                        cx,
                    )
                })
            } else {
                Ok(())
            };
            let follow = if let Err(error) = allowed {
                Some(Task::ready(Err(error.into())))
            } else {
                match (first, command_id.is_some()) {
                    (First::Send, true) => None,
                    (First::Send, false) => Some(cx.update(|cx| {
                        let sent = crate::quick_composer::workspace::send_existing(
                            machine.clone(),
                            (kept.project_id.clone(), cwd),
                            workspace.clone(),
                            SessionSendParams {
                                session_id,
                                text,
                                attachments,
                                presentation,
                                ..SessionSendParams::default()
                            },
                            admission.clone(),
                            workspace_preparation.clone(),
                            cx,
                        );
                        cx.background_spawn(async move { sent.await.map(|_| true) })
                    })),
                    (First::Open, _) => None,
                    (First::Draft, _) => Some(cx.update(|cx| {
                        let saved = save_draft(
                            machine.clone(),
                            SessionDraftParams {
                                session_id,
                                text,
                                attachments,
                                app: None,
                            },
                            work_in.is_none().then_some(workspace.clone()),
                            admission.clone(),
                            kept.draft.clone(),
                            cx,
                        );
                        cx.background_spawn(async move {
                            saved
                                .await
                                .map(|outcome| {
                                    outcome
                                        == crate::quick_composer::workspace::SavedDraft::Submitted
                                })
                                .map_err(|error| format!("{DRAFT_FAILED}: {error}").into())
                        })
                    })),
                }
            };
            let followed = match follow {
                Some(follow) => follow.await,
                None => Ok(true),
            };
            let _ = session.update(cx, |session, cx| {
                session.creating = false;
                session.project_id = Some(kept.project_id.clone());
                match followed {
                    Ok(saved_current) => {
                        session.created = None;
                        session.first_prompt_sent = first == First::Send;
                        if first != First::Open && saved_current {
                            session
                                .composer
                                .update(cx, |composer, cx| composer.saved_draft(cx));
                        }
                        cx.emit(NewSessionEvent::Created {
                            session_id: kept.session_id,
                            project_id: kept.project_id,
                            held: command_id.filter(|_| held),
                            start,
                            auto_worktree,
                        });
                        if let Some(opened) = opened {
                            let _ = opened.send(Ok(()));
                        }
                    }
                    Err(error) => {
                        session.created = Some(kept);
                        session.report_send_failure(first, error, cx);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn open_in_worktree(
        &mut self,
        tree: Worktree,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        if let Err(error) = self.admit_worktree(&tree.path, cx) {
            return Task::ready(Err(error));
        }
        if !matches!(self.choice, Choice::Ready(_)) {
            return Task::ready(Err(NOT_READY.to_owned()));
        }
        let (opened, answer) = oneshot::channel();
        self.opening = Some((tree, opened));
        self.create(String::new(), Vec::new(), First::Open, cx);
        cx.background_spawn(async move { answer.await.unwrap_or_else(|_| Err(STOPPED.to_owned())) })
    }

    fn open_project(&self, cx: &mut Context<Self>) -> Task<Result<String, String>> {
        let machine = self.machine.clone();
        let cwd = crate::scope::host_path(&self.cwd).1;
        let described =
            (cwd == "~").then(|| machine.request::<BackendDescribe>(NoParams::default(), cx));
        cx.spawn(async move |_, cx| {
            let cwd = match described {
                Some(described) => described.await.map_err(problem)?.home_dir,
                None => cwd,
            };
            let opened = cx
                .update(|cx| {
                    machine.request::<ProjectsOpen>(ProjectsOpenParams { cwd, app: None }, cx)
                })
                .await
                .map_err(problem)?;
            Ok(opened.id)
        })
    }
}

impl Render for NewSession {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let notices = self.notices(cx);
        let overview = self.render_overview_button(&theme, cx);
        let content = div()
            .flex()
            .flex_col()
            .absolute()
            .inset_0()
            .children(crate::settings::background::project_layer(
                (self.machine.id == minicode_connection::machines::MachineId::local())
                    .then_some(self.cwd.as_str()),
                true,
                window,
                cx,
            ))
            .child(
                empty_column()
                    .children(
                        notices
                            .into_iter()
                            .map(|notice| session_notice(&theme, notice)),
                    )
                    .child(self.composer.clone()),
            );
        crate::composer::file_drop::zone(self, div(), content, cx)
            .id("new-session")
            .debug_selector(|| "new-session".to_owned())
            .relative()
            .flex()
            .flex_1()
            .min_h_0()
            .size_full()
            .child(
                div()
                    .absolute()
                    .top(px(CONTROLS_TOP))
                    .right(px(CONTROLS_RIGHT))
                    .child(overview),
            )
    }
}

impl crate::composer::file_drop::DropHost for NewSession {
    fn drop_light(&self) -> &Entity<minicode_ui::drop_light::DropLight> {
        &self.drop_light
    }

    fn drop_composer(&self) -> &Entity<Composer> {
        &self.composer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_machine_without_a_harness_has_no_start_and_one_with_models_starts_there() {
        let empty = HostModelCatalog {
            models: Default::default(),
            errors: Default::default(),
        };
        let none = start_from(
            &ModelDefaults::default(),
            &LastUsedModel::default(),
            &[],
            &empty,
            Vec::new(),
        );
        assert_eq!(none, None);
        let catalog: HostModelCatalog = serde_json::from_value(serde_json::json!({
            "models": {"codex": [{"id": "codex:gpt", "harness": "codex", "name": "GPT"}]},
            "errors": {}
        }))
        .expect("a catalog");
        let start = start_from(
            &ModelDefaults::default(),
            &LastUsedModel::default(),
            &[],
            &catalog,
            Vec::new(),
        )
        .expect("a start");
        assert_eq!(
            (
                start.choice.harness,
                start.choice.model.as_str(),
                start.access
            ),
            (
                HarnessId::new("codex"),
                "codex:gpt",
                RuntimeMode::Supervised
            )
        );
    }

    #[test]
    fn a_failed_catalog_with_kept_models_does_not_win_over_a_usable_harness() {
        let catalog = serde_json::from_value(serde_json::json!({
            "models": {
                "claude": [{"id": "claude:kept", "harness": "claude", "name": "Kept"}],
                "codex": [{"id": "codex:gpt", "harness": "codex", "name": "GPT"}]
            },
            "errors": {"claude": "connection lost"}
        }))
        .expect("a catalog");
        let start = start_from(
            &ModelDefaults::default(),
            &LastUsedModel::default(),
            &[],
            &catalog,
            Vec::new(),
        )
        .expect("a start despite one failed harness");
        assert_eq!(start.choice.model, "codex:gpt");
    }

    #[gpui::test]
    fn a_new_session_draft_cannot_send_until_its_defaults_load(cx: &mut gpui::TestAppContext) {
        use minicode_app_client::rules::composer_action::ComposerPrimaryAction;
        use minicode_connection::machines::{MachineId, Machines};
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.update(|cx| {
            cx.set_global(minicode_ui::FieldColors::minicode(&theme));
            cx.set_global(theme);
        });
        let runtime = minicode_connection::runtime().expect("the connection runtime");
        let machines =
            cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
        let machine = Machine {
            machines: machines.clone(),
            id: MachineId::local(),
        };
        let session = cx.new(|cx| {
            NewSession::new(machine, "Mac".into(), Some("p1".into()), "/work".into(), cx)
        });
        session.update(cx, |session, _| session._loading = Task::ready(()));
        assert_eq!(
            session.read_with(cx, |session, _| session.choice.clone()),
            Choice::Loading
        );
        let composer = session.read_with(cx, |session, _| session.composer().clone());
        composer.update(cx, |composer, cx| composer.set_text("ship it", cx));
        let action = |cx: &mut gpui::TestAppContext| {
            composer.read_with(cx, |composer, cx| composer.primary_action(cx))
        };
        assert_eq!(action(cx), ComposerPrimaryAction::DisabledSend);
        let catalog: HostModelCatalog = serde_json::from_value(serde_json::json!({
            "models": {"codex": [{"id": "codex:gpt", "harness": "codex", "name": "GPT"}]},
            "errors": {"antigravity": "Antigravity isn't signed in on this machine."}
        }))
        .expect("a catalog");
        let start = start_from(
            &ModelDefaults::default(),
            &LastUsedModel::default(),
            &[],
            &catalog,
            Vec::new(),
        )
        .expect("a start");
        let listed = minicode_app_client::rules::models::ModelCatalogState::default()
            .read(HarnessId::new("codex"), &catalog)
            .expect("a listed catalog")
            .read(HarnessId::new("antigravity"), &catalog)
            .expect("the unrelated harness failed");
        cx.update(|cx| {
            ModelCatalogs::shared(cx).update(cx, |catalogs, cx| {
                catalogs.set_state(&machines, &MachineId::local(), Some("p1"), listed, cx)
            })
        });
        session.update(cx, |session, cx| {
            session.set_choice(Choice::Ready(start), cx)
        });
        assert_eq!(action(cx), ComposerPrimaryAction::Send);
        session.update(cx, |session, cx| {
            session.set_choice(Choice::Failed("models unavailable".into()), cx)
        });
        assert_eq!(action(cx), ComposerPrimaryAction::DisabledSend);
    }
}
