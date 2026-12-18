mod banner;
mod dismiss;
mod feed;
mod history;
mod list;
mod page;
mod runs;
mod view;

pub use page::{HISTORY_TAB, SETTINGS_TAB};

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{
    AnyElement, App, AppContext, ClipboardItem, Context, Div, Entity, EventEmitter, IntoElement,
    KeyDownEvent, Render, Role, ScrollHandle, SharedString, Subscription, Task, Window, div, point,
    prelude::*, px,
};
use jiff::tz::TimeZone;
use minicode_app_client::rules::automation_status::{
    Now, StatusFacts, StatusLook, automation_status_look,
};
use minicode_app_client::rules::automations::AUTOMATION_WEEKDAYS;
use minicode_app_client::rules::time::{ClockFormat, DateText};
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_protocol::automations::{
    Automation, AutomationIdParams, AutomationRun, AutomationRunStatus, AutomationScheduleKind,
    AutomationTriggerKind, AutomationUpsert, AutomationWorkspaceMode, AutomationsDelete,
    AutomationsRunNow, AutomationsRunsList, AutomationsUpsert, AutomationsUpsertParams,
};
use minicode_connection::minicode_protocol::minibot::{MinibotHome, MinibotProfile};
use minicode_connection::minicode_protocol::sessions::{
    RuntimeMode, SessionCancelParams, SessionsCancel,
};
use minicode_minibot_logic::rules::routines::{
    CUSTOM_SCHEDULE, NewRoutine, ScheduleChange, is_custom_schedule, routine_conditions,
    routine_schedule_label, routine_upsert, with_routine_schedule,
};
use minicode_theme::MiniTokens;
use minicode_ui::LucideIcon;
use minicode_ui::field::{Field, FieldEvent, FieldKind};

use crate::settings::cells::{cell, cell_text, choice, end, group, value_pill};
use crate::settings::{action, dialog, heading, icon_button, round_back};
use minicode_ui::a11y::Named;
use minicode_ui::focus::{self, ButtonFocus, TracksButton};

pub const CLOCK: ClockFormat = ClockFormat::TwentyFourHour;
pub const COPIED: Duration = Duration::from_millis(1500);
const WHEEL_ROW: gpui::Pixels = px(40.);
const WHEEL_ROWS: f32 = 5.;
const REPEATS: [(AutomationScheduleKind, &str); 4] = [
    (AutomationScheduleKind::Hourly, "Hourly"),
    (AutomationScheduleKind::Daily, "Daily"),
    (AutomationScheduleKind::Weekdays, "Weekdays"),
    (AutomationScheduleKind::Weekly, "Weekly"),
];

#[derive(Clone, Debug, PartialEq)]
pub enum RoutineCall {
    Upsert {
        automation: Box<AutomationUpsert>,
        must_exist: bool,
    },
    Delete(String),
    RunNow(String),
    RetryRunNow {
        id: String,
        command_id: String,
    },
    Runs(String),
    StopRun(String),
    Copy(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoutineTab {
    Settings,
    History,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoutineLeave {
    OpenRun {
        session_id: String,
        message_id: Option<String>,
    },
    AskMini {
        session_id: String,
        text: String,
    },
}

pub type Leave = std::rc::Rc<dyn Fn(RoutineLeave, &mut Window, &mut App)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choosing {
    Repeats,
    Day,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunNow {
    Pending,
    Uncertain(String),
    Refused(String),
}

pub const UNATTENDED_FULL_ACCESS: &str = "Runs unattended with full access";
pub const WAITING_FOR_MACHINE: &str = "Waiting for the machine…";
pub const MAY_HAVE_COMPLETED: &str = "This action may have completed. Retry to confirm.";

pub fn new_routine_draft(agent: &NewRoutine) -> AutomationUpsert {
    AutomationUpsert {
        id: String::new(),
        name: String::new(),
        prompt: String::new(),
        harness: agent.harness,
        model: agent.model.clone(),
        model_settings: Default::default(),
        cwd: agent.home_cwd.clone(),
        workspace_mode: AutomationWorkspaceMode::Worktree,
        worktree_cwd: String::new(),
        session_folder_id: String::new(),
        reuse_session: false,
        runtime_mode: RuntimeMode::FullAccess,
        trigger_kind: AutomationTriggerKind::Time,
        trigger_event: String::new(),
        schedule_kind: AutomationScheduleKind::Daily,
        minute: 0,
        time: "09:00".into(),
        day_of_week: 1,
        cron: None,
        triggers: Vec::new(),
        missed_run_grace_minutes: 720,
        enabled: true,
        target_session_id: None,
        worktree_base: None,
        title: None,
        agent_mode: None,
        mascot: None,
        creator_session_id: None,
        fallback_models: None,
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

fn pad(value: u32) -> String {
    format!("{value:02}")
}

pub fn wheel_of(time: &str) -> (u32, u32) {
    let hour = time
        .get(0..2)
        .and_then(|hour| hour.parse().ok())
        .unwrap_or(9)
        .min(23);
    let minute: u32 = time
        .get(3..5)
        .and_then(|minute| minute.parse().ok())
        .unwrap_or(0);
    let snapped = (f64::from(minute) / 5.).round() as u32 % 12 * 5;
    (hour, snapped)
}

struct Editor {
    routine_id: Option<String>,
    draft: AutomationUpsert,
    dirty: bool,
    busy: bool,
    error: Option<String>,
    runs: Option<Vec<AutomationRun>>,
    tab: RoutineTab,
    seen_run: (Option<i64>, Option<AutomationRunStatus>),
    name: Entity<Field>,
    prompt: Entity<Field>,
    confirm_delete: bool,
    choosing: Option<Choosing>,
    wheel: Option<(u32, u32)>,
    hours: ScrollHandle,
    minutes: ScrollHandle,
    hours_focus: ButtonFocus,
    minutes_focus: ButtonFocus,
    copied: Option<Task<()>>,
    _fields: [Subscription; 2],
}

pub struct Routines {
    pub(crate) in_settings: bool,
    pub machine_name: String,
    pub profile: Option<MinibotProfile>,
    pub agent: Option<NewRoutine>,
    pub routines: Option<Vec<Automation>>,
    pub error: Option<String>,
    pub leave: Option<Leave>,
    text: Box<dyn DateText>,
    tz: TimeZone,
    editor: Option<Editor>,
    run_now: std::collections::HashMap<String, RunNow>,
    sink: Option<(Entity<Machines>, MachineId)>,
    feeds: Vec<Task<()>>,
    agent_feed: Option<Task<()>>,
}

impl EventEmitter<RoutineCall> for Routines {}

impl Routines {
    pub fn new(machine_name: String, text: Box<dyn DateText>, tz: TimeZone) -> Self {
        Self {
            in_settings: false,
            machine_name,
            profile: None,
            agent: None,
            routines: None,
            error: None,
            leave: None,
            text,
            tz,
            editor: None,
            run_now: std::collections::HashMap::new(),
            sink: None,
            feeds: Vec::new(),
            agent_feed: None,
        }
    }

    pub fn set_agent(&mut self, agent: NewRoutine, cx: &mut Context<Self>) {
        self.agent = Some(agent);
        cx.notify();
    }

    pub fn set_routines(&mut self, rows: Vec<Automation>, cx: &mut Context<Self>) {
        self.routines = Some(rows);
        let refresh = self.editor.as_mut().and_then(|editor| {
            let id = editor.routine_id.clone()?;
            let routine = self
                .routines
                .iter()
                .flatten()
                .find(|row| row.definition.id == id)?;
            editor.draft.enabled = routine.definition.enabled;
            let seen = (routine.last_run_at, routine.last_run_status);
            (seen != editor.seen_run).then(|| {
                editor.seen_run = seen;
                id
            })
        });
        if let Some(id) = refresh {
            self.call(RoutineCall::Runs(id), cx);
        }
        cx.notify();
    }

    fn home(&self) -> Option<&MinibotHome> {
        self.profile.as_ref()?.home.as_ref()
    }

    fn bot_name(&self) -> String {
        self.profile
            .as_ref()
            .map_or_else(|| "Mini".to_owned(), |profile| profile.name.clone())
    }

    pub fn shown(&self) -> Option<Vec<&Automation>> {
        let home = self.home()?;
        Some(
            self.routines
                .as_ref()?
                .iter()
                .filter(|row| {
                    row.definition.target_session_id.as_deref() == Some(home.session_id.as_str())
                })
                .collect(),
        )
    }

    pub fn schedule_label(&self, routine: &AutomationUpsert) -> String {
        routine_schedule_label(routine, CLOCK, self.text.as_ref())
    }

    fn now(&self) -> Now<'_> {
        Now {
            at_ms: now_ms(),
            clock: CLOCK,
            tz: &self.tz,
            text: self.text.as_ref(),
        }
    }

    pub fn status_look(&self, routine: &Automation) -> StatusLook {
        automation_status_look(&StatusFacts::of(routine), &self.now())
    }

    fn opened(&self, editor: &Editor) -> Option<&Automation> {
        let id = editor.routine_id.as_ref()?;
        self.routines
            .iter()
            .flatten()
            .find(|row| &row.definition.id == id)
    }

    pub fn tab(&self) -> Option<RoutineTab> {
        self.editor.as_ref().map(|editor| editor.tab)
    }

    pub fn set_tab(&mut self, tab: RoutineTab, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            editor.tab = tab;
        }
        cx.notify();
    }

    pub fn wheel(&self) -> Option<(u32, u32)> {
        self.editor.as_ref()?.wheel
    }

    pub fn editing(&self) -> Option<&AutomationUpsert> {
        self.editor.as_ref().map(|editor| &editor.draft)
    }

    pub(crate) fn can_create(&self) -> bool {
        self.editor.is_none() && self.agent.is_some()
    }

    fn call(&mut self, call: RoutineCall, cx: &mut Context<Self>) {
        cx.emit(call.clone());
        let Some((machines, machine)) = self.sink.clone() else {
            return;
        };
        let on = machines.read(cx);
        match call {
            RoutineCall::Upsert {
                automation,
                must_exist,
            } => {
                let task = on.request::<AutomationsUpsert>(
                    &machine,
                    AutomationsUpsertParams {
                        automation: *automation,
                        must_exist,
                        app: None,
                    },
                    cx,
                );
                cx.spawn(async move |this, cx| {
                    let result = task.await.map(|_| ()).map_err(|error| error.to_string());
                    let _gone = this.update(cx, |this, cx| this.saved(result, cx));
                })
                .detach();
            }
            RoutineCall::Delete(id) => {
                let task = on.request::<AutomationsDelete>(&machine, id_params(id), cx);
                cx.spawn(async move |this, cx| {
                    let result = task.await.map(|_| ()).map_err(|error| error.to_string());
                    let _gone = this.update(cx, |this, cx| this.deleted(result, cx));
                })
                .detach();
            }
            RoutineCall::RunNow(id) => {
                let task = on.request::<AutomationsRunNow>(&machine, id_params(id.clone()), cx);
                cx.spawn(async move |this, cx| {
                    let result = task.await.map(|_| ());
                    let _gone = this.update(cx, |this, cx| this.ran(&id, result, cx));
                })
                .detach();
            }
            RoutineCall::RetryRunNow { id, command_id } => {
                let task = on.retry::<AutomationsRunNow>(&machine, command_id, cx);
                cx.spawn(async move |this, cx| {
                    let result = task.await.map(|_| ());
                    let _gone = this.update(cx, |this, cx| this.ran(&id, result, cx));
                })
                .detach();
            }
            RoutineCall::Runs(id) => {
                let task = on.request::<AutomationsRunsList>(&machine, id_params(id), cx);
                cx.spawn(async move |this, cx| {
                    let result = task.await.map_err(|error| error.to_string());
                    let _gone = this.update(cx, |this, cx| this.runs(result, cx));
                })
                .detach();
            }
            RoutineCall::StopRun(session_id) => {
                let task = on.request::<SessionsCancel>(
                    &machine,
                    SessionCancelParams {
                        session_id,
                        run_id: None,
                        agents: Some(true),
                        app: None,
                    },
                    cx,
                );
                cx.spawn(async move |this, cx| {
                    if let Err(error) = task.await {
                        let _gone = this.update(cx, |this, cx| this.report(error.to_string(), cx));
                    }
                })
                .detach();
            }
            RoutineCall::Copy(id) => cx.write_to_clipboard(ClipboardItem::new_string(id)),
        }
    }

    pub fn open(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        let existing = id.as_ref().and_then(|id| {
            self.routines
                .iter()
                .flatten()
                .find(|row| &row.definition.id == id)
                .cloned()
        });
        let draft = match (&existing, &self.agent) {
            (Some(routine), _) => routine.definition.clone(),
            (None, Some(agent)) => new_routine_draft(agent),
            (None, None) => return,
        };
        let name = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_label("Routine name");
            field.set_placeholder("Name", cx);
            field.set_text(draft.name.clone(), cx);
            field
        });
        let bot = self.bot_name();
        let prompt = cx.new(|cx| {
            let mut field = Field::new(FieldKind::MultiLine, cx);
            field.set_label(format!("What {bot} does"));
            field.set_placeholder(format!("What should {bot} do each time?"), cx);
            field.set_text(draft.prompt.clone(), cx);
            field
        });
        let named = cx.subscribe(&name, |this, field, event: &FieldEvent, cx| {
            if *event == FieldEvent::Changed {
                let text = field.read(cx).text().to_owned();
                this.patch(|draft| draft.name = text, cx);
            }
        });
        let prompted = cx.subscribe(&prompt, |this, field, event: &FieldEvent, cx| {
            if *event == FieldEvent::Changed {
                let text = field.read(cx).text().to_owned();
                this.patch(|draft| draft.prompt = text, cx);
            }
        });
        let routine_id = existing
            .as_ref()
            .map(|routine| routine.definition.id.clone());
        self.editor = Some(Editor {
            routine_id: routine_id.clone(),
            draft,
            dirty: false,
            busy: false,
            error: None,
            runs: None,
            tab: RoutineTab::Settings,
            seen_run: existing.as_ref().map_or((None, None), |routine| {
                (routine.last_run_at, routine.last_run_status)
            }),
            name,
            prompt,
            confirm_delete: false,
            choosing: None,
            wheel: None,
            hours: ScrollHandle::new(),
            minutes: ScrollHandle::new(),
            hours_focus: ButtonFocus::new(cx),
            minutes_focus: ButtonFocus::new(cx),
            copied: None,
            _fields: [named, prompted],
        });
        if let Some(id) = routine_id {
            self.call(RoutineCall::Runs(id), cx);
        }
        cx.notify();
    }

    pub fn back(&mut self, cx: &mut Context<Self>) {
        self.editor = None;
        cx.notify();
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        let Some((id, tab)) = self
            .editor
            .as_ref()
            .map(|editor| (editor.routine_id.clone(), editor.tab))
        else {
            return;
        };
        self.open(id, cx);
        self.set_tab(tab, cx);
    }

    fn report(&mut self, error: String, cx: &mut Context<Self>) {
        match &mut self.editor {
            Some(editor) => editor.error = Some(error),
            None => self.error = Some(error),
        }
        cx.notify();
    }

    fn patch(&mut self, change: impl FnOnce(&mut AutomationUpsert), cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            let before = editor.draft.clone();
            change(&mut editor.draft);
            editor.dirty |= editor.draft != before;
            cx.notify();
        }
    }

    pub fn schedule(&mut self, change: ScheduleChange, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            editor.draft = with_routine_schedule(&editor.draft, change);
            editor.dirty = true;
            cx.notify();
        }
    }

    pub fn save(&mut self, cx: &mut Context<Self>) {
        let created = self.agent.clone();
        let Some(editor) = &mut self.editor else {
            return;
        };
        if editor.busy {
            return;
        }
        editor.busy = true;
        editor.error = None;
        let must_exist = !editor.draft.id.is_empty();
        let mut new_id = || uuid::Uuid::new_v4().to_string();
        let automation = routine_upsert(&editor.draft, created.as_ref(), &mut new_id);
        self.call(
            RoutineCall::Upsert {
                automation: Box::new(automation),
                must_exist,
            },
            cx,
        );
        cx.notify();
    }

    pub fn saved(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            if let Err(error) = result {
                self.error = Some(error);
            }
            cx.notify();
            return;
        };
        editor.busy = false;
        match result {
            Ok(()) if editor.routine_id.is_some() => editor.dirty = false,
            Ok(()) => self.editor = None,
            Err(error) => editor.error = Some(error),
        }
        cx.notify();
    }

    pub fn toggle(&mut self, id: &str, enabled: bool, cx: &mut Context<Self>) {
        let Some(routine) = self
            .routines
            .iter()
            .flatten()
            .find(|row| row.definition.id == id)
        else {
            return;
        };
        let draft = AutomationUpsert {
            enabled,
            ..routine.definition.clone()
        };
        if let Some(editor) = self
            .editor
            .as_mut()
            .filter(|editor| editor.routine_id.as_deref() == Some(id))
        {
            editor.draft.enabled = enabled;
        }
        let mut new_id = || uuid::Uuid::new_v4().to_string();
        let automation = routine_upsert(&draft, self.agent.as_ref(), &mut new_id);
        self.call(
            RoutineCall::Upsert {
                automation: Box::new(automation),
                must_exist: true,
            },
            cx,
        );
    }

    pub fn deleted(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        match result {
            Ok(()) => self.editor = None,
            Err(error) => {
                if let Some(editor) = &mut self.editor {
                    editor.error = Some(error);
                }
            }
        }
        cx.notify();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self
            .editor
            .as_ref()
            .and_then(|editor| editor.routine_id.clone())
        else {
            return;
        };
        self.call(RoutineCall::Copy(id), cx);
        let reset = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED).await;
            let _gone = this.update(cx, |this, cx| {
                if let Some(editor) = &mut this.editor {
                    editor.copied = None;
                }
                cx.notify();
            });
        });
        if let Some(editor) = &mut self.editor {
            editor.copied = Some(reset);
        }
        cx.notify();
    }
}

fn repeat_label(kind: AutomationScheduleKind) -> &'static str {
    REPEATS
        .iter()
        .find(|(known, _)| *known == kind)
        .map_or(CUSTOM_SCHEDULE, |(_, label)| label)
}

fn id_params(id: String) -> AutomationIdParams {
    AutomationIdParams { id, app: None }
}

impl Render for Routines {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = minicode_ui::minibot_tokens(cx).clone();
        let Some(editor) = self.editor.take() else {
            return div().w_full().child(self.list(&look, cx));
        };
        let body = self.page(&editor, &look, cx);
        let dialog = self.dialog(&editor, &look, window, cx);
        self.editor = Some(editor);
        div().w_full().child(body).children(dialog)
    }
}

pub fn open(
    machines: Entity<Machines>,
    machine: MachineId,
    machine_name: String,
    cx: &mut App,
) -> Entity<Routines> {
    cx.new(|cx| Routines::connected(machines, machine, machine_name, cx))
}

pub(crate) fn new_action(
    routines: Entity<Routines>,
    look: &MiniTokens,
) -> gpui::Stateful<gpui::Div> {
    use minicode_ui::a11y::Named;
    action("new-routine", "", look)
        .named(gpui::Role::Button, "New routine")
        .size(px(60.))
        .flex_none()
        .p_0()
        .justify_center()
        .rounded_full()
        .bg(look.accent)
        .text_color(look.accent_ink)
        .child(minicode_ui::Icon::new(
            minicode_ui::LucideIcon::Plus,
            px(26.),
            look.accent_ink,
        ))
        .on_click(move |_, _, cx| routines.update(cx, |routines, cx| routines.open(None, cx)))
}
