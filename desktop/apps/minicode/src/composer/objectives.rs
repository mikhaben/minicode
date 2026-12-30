use std::rc::Rc;

use gpui::{
    AnyElement, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement,
    ParentElement, Role, Styled, Subscription, div, prelude::*, px,
};
use minicode_connection::minicode_protocol::sessions::{
    HostSession, SessionAddObjectiveParams, SessionsAddObjective,
};
use minicode_theme::Theme;
use minicode_ui::icon::HugeIcon;

use super::Composer;
use super::mode_pill::{ModeLook, ModePill};
use crate::composer_files::{PlusRow, plus_row};
use crate::drafts::DraftStart;
use crate::objective_editor::{
    Known, KnownObjective, ObjectiveEditor, ObjectiveEditorEvent, objectives_limit_error,
};
use minicode_app_core::problem::problem;
use minicode_display::objectives::normalize_objective;
use minicode_ui::type_scale::{PX_11, TextStep, TypeScaled};

pub const OBJECTIVE_ROW: &str = "composer-plus-objective";
pub const OBJECTIVES_PILL: &str = "composer-objectives-pill";
pub const OBJECTIVE_ERROR: &str = "composer-objective-error";
const OBJECTIVE: &str = "Objective";
const OBJECTIVE_DETAIL: &str = "Keep a goal or instruction in context";
const CLEAR_OBJECTIVES: &str = "Clear objectives";
const ERROR_PAD_X: f32 = 4.;
const ERROR_TEXT: TextStep = PX_11;
const ERROR_LINE: f32 = 16.;

#[derive(Default)]
pub(super) struct Objectives {
    offered: bool,
    session_id: Option<String>,
    held: Vec<KnownObjective>,
    local: Vec<String>,
    error: Option<Refusal>,
    editor: Option<(Entity<ObjectiveEditor>, Subscription)>,
}

struct Refusal {
    prompt: String,
    message: String,
}

impl Composer {
    pub(super) fn follow_objectives(&mut self, host: &HostSession) {
        let objectives = &mut self.objectives;
        objectives.offered = host.session.inbox_ask.is_none();
        objectives.session_id = Some(host.session.id.clone());
        objectives.held = host
            .objectives
            .iter()
            .map(|objective| KnownObjective {
                id: Some(objective.id.clone()),
                text: objective.text.clone(),
            })
            .collect();
        objectives.local.clear();
    }

    pub(super) fn follow_draft_objectives(&mut self) {
        let objectives = &mut self.objectives;
        if objectives.session_id.take().is_some() {
            objectives.held.clear();
        }
        objectives.offered = self.inbox.is_none();
    }

    pub(super) fn objectives_offered(&self) -> bool {
        self.objectives.offered
    }

    pub fn draft_start(&self) -> DraftStart {
        DraftStart {
            objectives: self.new_chat_objectives().unwrap_or_default(),
            operator: self.objectives.session_id.is_none() && self.operator_on(),
        }
    }

    pub fn restore_draft_start(&mut self, start: DraftStart, cx: &mut Context<Self>) {
        self.restore_draft_objectives(start.objectives);
        self.restore_draft_operator(start.operator);
        cx.notify();
    }

    pub fn new_chat_objectives(&self) -> Option<Vec<String>> {
        let local = &self.objectives.local;
        (self.objectives.offered && !local.is_empty()).then(|| local.clone())
    }

    pub(super) fn restore_draft_objectives(&mut self, objectives: Vec<String>) {
        if self.objectives.session_id.is_none() {
            self.objectives.local = objectives;
        }
    }

    fn known_objectives(&self) -> Vec<KnownObjective> {
        match self.objectives.session_id {
            Some(_) => self.objectives.held.clone(),
            None => self
                .objectives
                .local
                .iter()
                .map(|text| KnownObjective {
                    id: None,
                    text: text.clone(),
                })
                .collect(),
        }
    }

    pub(super) fn add_objective(&mut self, text: Option<&str>, cx: &mut Context<Self>) {
        if !self.objectives.offered {
            return;
        }
        self.objectives.error = None;
        let Some(text) = text else {
            self.open_objective_editor(cx);
            return;
        };
        let prompt = self.field.read(cx).text().to_owned();
        let normalized = normalize_objective(text);
        let mut texts: Vec<String> = self
            .known_objectives()
            .into_iter()
            .map(|objective| objective.text)
            .collect();
        texts.push(normalized.clone());
        if let Some(message) = objectives_limit_error(&texts) {
            self.refuse_objective(prompt, message, cx);
            return;
        }
        let Some(session_id) = self.objectives.session_id.clone() else {
            self.objectives.local.push(normalized);
            self.clear_objective_prompt(&prompt, cx);
            return;
        };
        let request = self.machine.request::<SessionsAddObjective>(
            SessionAddObjectiveParams {
                session_id,
                text: normalized,
                app: None,
            },
            cx,
        );
        cx.spawn(async move |composer, cx| {
            let added = request.await;
            let _gone = composer.update(cx, |composer, cx| match added {
                Ok(_) => composer.clear_objective_prompt(&prompt, cx),
                Err(error) => composer.refuse_objective(prompt, problem(error), cx),
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn objective_command(&mut self, rest: &str, cx: &mut Context<Self>) {
        if !normalize_objective(rest).is_empty() {
            self.add_objective(Some(rest), cx);
            return;
        }
        let prompt = self.field.read(cx).text().to_owned();
        self.add_objective(None, cx);
        self.clear_objective_prompt(&prompt, cx);
    }

    fn clear_objective_prompt(&mut self, prompt: &str, cx: &mut Context<Self>) {
        if self.field.read(cx).text() == prompt {
            self.field.update(cx, |field, cx| {
                field.take(cx);
            });
        }
        cx.notify();
    }

    fn refuse_objective(&mut self, prompt: String, message: String, cx: &mut Context<Self>) {
        self.objectives.error = Some(Refusal { prompt, message });
        cx.notify();
    }

    fn open_objective_editor(&mut self, cx: &mut Context<Self>) {
        let composer = cx.weak_entity();
        let known: Known = Rc::new(move |cx| {
            composer
                .upgrade()
                .map(|composer| composer.read(cx).known_objectives())
                .unwrap_or_default()
        });
        let editor = cx.new(|cx| ObjectiveEditor::new(None, known, cx));
        let field = editor.read(cx).field().focus_handle(cx);
        self.focus_soon(field, cx);
        let events = cx.subscribe(
            &editor,
            |composer: &mut Self, editor, event, cx| match event {
                ObjectiveEditorEvent::Save(text) => {
                    composer.save_objective(editor, text.clone(), cx)
                }
                ObjectiveEditorEvent::Cancel => composer.close_objective_editor(cx),
            },
        );
        self.objectives.editor = Some((editor, events));
        cx.notify();
    }

    fn close_objective_editor(&mut self, cx: &mut Context<Self>) {
        self.objectives.editor = None;
        let field = self.field.focus_handle(cx);
        self.focus_soon(field, cx);
        cx.notify();
    }

    fn save_objective(
        &mut self,
        editor: Entity<ObjectiveEditor>,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let Some(session_id) = self.objectives.session_id.clone() else {
            self.objectives.local.push(text);
            self.close_objective_editor(cx);
            return;
        };
        let request = self.machine.request_as::<SessionsAddObjective>(
            SessionAddObjectiveParams {
                session_id,
                text,
                app: None,
            },
            editor.read(cx).command_id(),
            cx,
        );
        cx.spawn(async move |composer, cx| {
            let added = request.await;
            let _gone = composer.update(cx, |composer, cx| match added {
                Ok(_) => composer.close_objective_editor(cx),
                Err(error) => editor.update(cx, |editor, cx| editor.failed(problem(error), cx)),
            });
        })
        .detach();
    }

    fn clear_objectives(&mut self, cx: &mut Context<Self>) {
        self.objectives.local.clear();
        cx.notify();
    }

    pub fn objective_error(&self, cx: &gpui::App) -> Option<&str> {
        let refusal = self.objectives.error.as_ref()?;
        (self.field.read(cx).text() == refusal.prompt).then_some(refusal.message.as_str())
    }

    pub(super) fn objective_editor(&self) -> Option<Entity<ObjectiveEditor>> {
        self.objectives
            .editor
            .as_ref()
            .map(|(editor, _)| editor.clone())
    }

    pub(super) fn objective_plus_row(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.objectives.offered {
            return None;
        }
        let composer = cx.entity().downgrade();
        Some(plus_row(
            PlusRow {
                id: OBJECTIVE_ROW,
                icon: HugeIcon::Target,
                icon_ink: theme.text_tertiary,
                label: OBJECTIVE,
                detail: OBJECTIVE_DETAIL,
                checked: false,
            },
            theme,
            move |_, cx| {
                let _gone = composer.update(cx, |composer, cx| {
                    composer.plus_open = false;
                    composer.add_objective(None, cx);
                });
            },
        ))
    }

    pub(super) fn render_objectives_pill(&self, cx: &mut Context<Self>) -> Option<ModePill> {
        let count = self.new_chat_objectives()?.len();
        let composer = cx.entity().downgrade();
        Some(ModePill::new(
            OBJECTIVES_PILL,
            HugeIcon::Target,
            format!("{count} objectives"),
            CLEAR_OBJECTIVES,
            ModeLook::Quiet,
            move |_, cx| {
                let _gone = composer.update(cx, |composer, cx| composer.clear_objectives(cx));
            },
        ))
    }

    pub(super) fn render_objective_error(
        &self,
        theme: &Theme,
        cx: &gpui::App,
    ) -> Option<AnyElement> {
        let message = self.objective_error(cx)?.to_owned();
        Some(
            div()
                .id(OBJECTIVE_ERROR)
                .debug_selector(|| OBJECTIVE_ERROR.to_owned())
                .role(Role::Alert)
                .px(px(ERROR_PAD_X))
                .text_step(ERROR_TEXT)
                .line_height(px(ERROR_LINE))
                .text_color(theme.failed)
                .child(message)
                .into_any_element(),
        )
    }
}
