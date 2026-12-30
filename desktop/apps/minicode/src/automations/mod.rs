mod actions;
mod banners;
mod delivery;
mod editor;
mod editor_view;
mod history;
mod picker;
mod triggers;
mod view;

pub use actions::AutomationAction;
pub use banners::{
    ASK_AGENT_TO_FIX, FIX, OPEN_RUN, UNARCHIVE_AND_RESUME, spoken_time, tone_colour,
};

pub use editor::{DraftSources, Editor, EditorTab, Forges, MAY_HAVE_STARTED};
pub use editor_view::{DELETE, HISTORY_TAB, RUN_NOW, SETTINGS_TAB};
pub use picker::{PICKER_TITLE, SCRATCH};
pub use triggers::{ADD_TRIGGER, CUSTOM_SCHEDULE, NOT_CONNECTED, REMOVE_TRIGGER};

use std::collections::HashSet;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::{
    App, AppContext, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, Global,
    ScrollHandle, Subscription, Task, Window,
};
use minicode_app_client::rules::appearance::{ProjectFields, resolve_project_appearance};
use minicode_app_client::rules::automation_status::unseen_issue_at;
use minicode_app_client::rules::automation_templates::TemplateCategory;
use minicode_app_client::rules::automations::{
    apply_triggers, automation_trigger_label, run_trigger_label,
};
use minicode_app_client::rules::time::ClockFormat;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::automations::{
    Automation, AutomationIdParams, AutomationRun, AutomationRunStatus, AutomationTriggerKind,
    AutomationsDelete, AutomationsMarkIssueSeen, AutomationsMarkIssueSeenParams,
    AutomationsRunsList, AutomationsTopic, AutomationsUpsert, AutomationsUpsertParams,
};
use minicode_ui::field::{Field, FieldEvent, FieldKind};
use minicode_ui::popover::AnchorSlot;

use crate::listing::Clock;
use crate::machine::Machine;
use crate::project_picker::{PickerProject, plain_mark};
use crate::rail::ProjectMark;
use minicode_app_core::problem::problem;
use minicode_connection::model_catalogs::ModelCatalogs;

const COPIED_FOR: Duration = Duration::from_millis(1500);
pub const SEARCH: &str = "Search";
pub const SEARCH_LABEL: &str = "Search automations";

pub type MachineFor = Rc<dyn Fn(&str, &App) -> Option<Machine>>;
pub type ProjectFor = Rc<dyn Fn(&str, &App) -> Option<PickerProject>>;

struct RememberedAutomation(Option<String>);

impl Global for RememberedAutomation {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutomationsEvent {
    Action(AutomationAction),
}

pub fn grant_mentioned(
    machine: &Machine,
    session_id: &str,
    text: &str,
    cx: &mut App,
) -> Task<Result<(), String>> {
    let grants: Vec<_> = minicode_app_client::rules::automation_mentions::mentioned_automations(
        text,
    )
    .into_iter()
    .map(|id| {
        machine.request::<minicode_connection::minicode_protocol::automations::AutomationsGrant>(
            minicode_connection::minicode_protocol::automations::AutomationsGrantParams {
                id,
                session_id: session_id.to_owned(),
                app: None,
            },
            cx,
        )
    })
    .collect();
    cx.background_spawn(async move {
        for grant in grants {
            grant.await.map_err(|error| {
                format!("Giving this chat its named automation failed: {error}")
            })?;
        }
        Ok(())
    })
}

pub fn user_clock(cx: &App) -> Clock {
    cx.try_global::<crate::settings::appearance::Preferences>()
        .map_or_else(Clock::system, |prefs| Clock::preferred(&prefs.clock))
}

pub fn status_look(
    automation: &Automation,
    cx: &App,
) -> minicode_app_client::rules::automation_status::StatusLook {
    let clock = user_clock(cx);
    minicode_app_client::rules::automation_status::automation_status_look(
        &minicode_app_client::rules::automation_status::StatusFacts::of(automation),
        &minicode_app_client::rules::automation_status::Now {
            at_ms: now_ms(),
            clock: clock.format,
            tz: &clock.tz,
            text: clock.text.as_ref(),
        },
    )
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

pub fn project_label(cwd: &str) -> String {
    resolve_project_appearance(cwd, ProjectFields::default()).label
}

pub fn visible_automations<'a>(
    rows: &'a [Automation],
    query: &str,
    label: impl Fn(&str) -> String,
) -> Vec<&'a Automation> {
    let needle = query.trim().to_lowercase();
    rows.iter()
        .filter(|automation| {
            let definition = &automation.definition;
            needle.is_empty()
                || format!(
                    "{}\n{}\n{}\n{}",
                    definition.name,
                    definition.prompt,
                    label(&definition.cwd),
                    definition.cwd
                )
                .to_lowercase()
                .contains(&needle)
        })
        .collect()
}

pub fn chosen_automation(
    rows: &[Automation],
    current: Option<&str>,
    remembered: Option<&str>,
) -> Option<String> {
    current
        .or(remembered)
        .filter(|preferred| rows.iter().any(|row| row.definition.id == *preferred))
        .map(str::to_owned)
        .or_else(|| rows.first().map(|row| row.definition.id.clone()))
}

pub fn card_trigger_label(automation: &Automation, clock: ClockFormat) -> String {
    let triggers = &automation.definition.triggers;
    let Some(first) = triggers.first() else {
        return "No trigger".to_owned();
    };
    let label = automation_trigger_label(first, clock, &*minicode_app_core::clock::system_dates());
    if triggers.len() > 1 {
        format!("{label} +{}", triggers.len() - 1)
    } else {
        label
    }
}

pub fn card_failure(automation: &Automation) -> Option<&str> {
    matches!(
        automation.last_run_status,
        Some(AutomationRunStatus::Failed | AutomationRunStatus::Interrupted)
    )
    .then_some(automation.last_run_error.as_deref())
    .flatten()
}

pub fn run_status_label(status: AutomationRunStatus) -> &'static str {
    match status {
        AutomationRunStatus::Waiting => "Waiting",
        AutomationRunStatus::Succeeded => "Succeeded",
        AutomationRunStatus::Failed => "Failed",
        AutomationRunStatus::Skipped => "Skipped",
        AutomationRunStatus::Cancelled => "Cancelled",
        AutomationRunStatus::Running => "Running",
        AutomationRunStatus::Interrupted => "Interrupted",
        AutomationRunStatus::Unknown => "Unknown",
        AutomationRunStatus::Pending => "Pending",
    }
}

pub fn skipped_label(run: &AutomationRun) -> Option<String> {
    let missed = run.missed.filter(|missed| missed.count > 1)?;
    Some(format!(
        "Skipped {}{} times",
        if missed.capped { "more than " } else { "" },
        missed.count
    ))
}

pub(super) use minicode_app_client::rules::automations::automation_kind_label as trigger_name;

pub fn run_trigger(
    run: &AutomationRun,
    automation: &Automation,
    clock: ClockFormat,
) -> (AutomationTriggerKind, String) {
    run_trigger_label(
        run,
        automation,
        clock,
        &*minicode_app_core::clock::system_dates(),
    )
}

pub struct AutomationsView {
    pub(crate) title_inset: f32,
    machine: Machine,
    machine_for: MachineFor,
    project_for: ProjectFor,
    rows: Option<Vec<Automation>>,
    feed_error: Option<String>,
    error: Option<String>,
    selected: Option<String>,
    runs: Vec<AutomationRun>,
    copied: bool,
    clock: Clock,
    query: Entity<Field>,
    list_scroll: ScrollHandle,
    detail_scroll: ScrollHandle,
    focus: FocusHandle,
    _feed: Task<()>,
    _runs: Option<Task<()>>,
    _copied: Option<Task<()>>,
    catalogs: Entity<ModelCatalogs>,
    _catalogs: Subscription,
    _query: Subscription,
    picker_open: bool,
    category: TemplateCategory,
    editor: Option<Editor>,
    saving: bool,
    running: Option<String>,
    uncertain: Vec<String>,
    forges: Forges,
    sources: DraftSources,
    _start: Option<Task<()>>,
    _forges: Option<Task<()>>,
    _fallbacks: Option<Task<()>>,
    new_menu: bool,
    new_anchor: AnchorSlot,
    confirm_delete: Option<minicode_ui::modal::ModalFocus>,
    reveal_since: Option<Instant>,
    pending_reveal: bool,
    delivery_slot: AnchorSlot,
    _reveal: Option<Task<()>>,
    marked: HashSet<(String, i64)>,
}

impl EventEmitter<AutomationsEvent> for AutomationsView {}

impl Focusable for AutomationsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl AutomationsView {
    pub fn new(
        machine: Machine,
        machine_for: MachineFor,
        project_for: ProjectFor,
        automation_id: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_placeholder(SEARCH, cx);
            field.set_label(SEARCH_LABEL);
            field
        });
        let typed = cx.subscribe(&query, |_, _, event: &FieldEvent, cx| {
            if *event == FieldEvent::Changed {
                cx.notify();
            }
        });
        let clock = user_clock(cx);
        let picker_open = automation_id.is_none();
        let selected = automation_id.or_else(|| {
            cx.try_global::<RememberedAutomation>()
                .and_then(|remembered| remembered.0.clone())
        });
        let feed = Self::follow(machine.clone(), cx);
        let catalogs = ModelCatalogs::shared(cx);
        catalogs.update(cx, |catalogs, cx| {
            catalogs.ensure(&machine.machines, &machine.id, cx)
        });
        let named = cx.observe(&catalogs, |view: &mut Self, _, cx| {
            view.sync_fallbacks(cx);
            cx.notify();
        });
        Self {
            title_inset: 0.,
            machine,
            machine_for,
            project_for,
            rows: None,
            feed_error: None,
            error: None,
            selected,
            runs: Vec::new(),
            copied: false,
            clock,
            query,
            list_scroll: ScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            _feed: feed,
            _runs: None,
            _copied: None,
            catalogs,
            _catalogs: named,
            _query: typed,
            picker_open,
            category: TemplateCategory::Popular,
            editor: None,
            saving: false,
            running: None,
            uncertain: Vec::new(),
            forges: Forges::default(),
            sources: DraftSources::default(),
            _start: None,
            _forges: None,
            _fallbacks: None,
            new_menu: false,
            new_anchor: AnchorSlot::default(),
            confirm_delete: None,
            reveal_since: None,
            pending_reveal: false,
            delivery_slot: AnchorSlot::default(),
            _reveal: None,
            marked: HashSet::new(),
        }
    }

    pub fn model_name(
        &self,
        definition: &minicode_connection::minicode_protocol::automations::AutomationUpsert,
        cx: &App,
    ) -> String {
        let machine = (self.machine_for)(&definition.cwd, cx)
            .map_or_else(|| self.machine.id.clone(), |machine| machine.id);
        self.catalogs
            .read(cx)
            .display_name(&machine, &definition.model)
            .to_owned()
    }

    pub fn project_look(&self, cwd: &str, cx: &App) -> (String, ProjectMark) {
        (self.project_for)(cwd, cx).map_or_else(
            || (project_label(cwd), plain_mark(cwd)),
            |project| (project.label, project.mark),
        )
    }

    pub fn loading(&self) -> bool {
        self.rows.is_none() && self.feed_error.is_none()
    }

    pub fn rows(&self) -> Option<&[Automation]> {
        self.rows.as_deref()
    }

    pub fn selected_id(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    pub fn runs(&self) -> &[AutomationRun] {
        &self.runs
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref().or(self.feed_error.as_deref())
    }

    pub fn copied(&self) -> bool {
        self.copied
    }

    pub(super) fn selected(&self) -> Option<&Automation> {
        let id = self.selected.as_deref()?;
        self.rows
            .as_ref()?
            .iter()
            .find(|row| row.definition.id == id)
    }

    fn follow(machine: Machine, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |view, cx| {
            let subscribed =
                cx.update(|cx| machine.subscribe::<AutomationsTopic>(Default::default(), cx));
            let mut subscription = match subscribed {
                Ok(subscription) => subscription,
                Err(error) => {
                    let _gone = view.update(cx, |view, cx| {
                        view.feed_error = Some(format!("Automations unavailable: {error}"));
                        cx.notify();
                    });
                    return;
                }
            };
            while let Some(step) = subscription.next().await {
                let gone = view.update(cx, |view, cx| {
                    match step {
                        Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                            view.feed_error = None;
                            view.set_rows(data, cx);
                        }
                        Ok(Step::End { reason, .. }) => {
                            view.feed_error = Some(format!("Automations unavailable: {reason:?}"));
                        }
                        Err(error) => {
                            view.feed_error = Some(format!("Automations unavailable: {error}"))
                        }
                        Ok(_) => {}
                    }
                    cx.notify();
                });
                if gone.is_err() {
                    return;
                }
            }
        })
    }

    pub fn set_rows(&mut self, rows: Vec<Automation>, cx: &mut Context<Self>) {
        let remembered = cx
            .try_global::<RememberedAutomation>()
            .and_then(|remembered| remembered.0.clone());
        let selected = chosen_automation(&rows, self.selected.as_deref(), remembered.as_deref());
        if let Some(id) = &selected {
            self.forget_copied_unless(id);
        }
        self.selected = selected;
        let machines: Vec<Machine> = rows
            .iter()
            .filter_map(|row| (self.machine_for)(&row.definition.cwd, cx))
            .collect();
        for machine in machines {
            self.catalogs.update(cx, |catalogs, cx| {
                catalogs.ensure(&machine.machines, &machine.id, cx);
            });
        }
        self.rows = Some(rows);
        self.selection_changed(cx);
    }

    pub fn on_details_page(&self) -> bool {
        !self.picker_open && self.editor.as_ref().is_some_and(|editor| !editor.is_new())
    }

    fn mark_seen(&mut self, cx: &mut Context<Self>) {
        if !self.on_details_page() {
            return;
        }
        let Some((id, at)) = self
            .selected()
            .and_then(|row| Some((row.definition.id.clone(), unseen_issue_at(row)?)))
        else {
            return;
        };
        if !self.marked.insert((id.clone(), at)) {
            return;
        }
        let request = self.machine.request::<AutomationsMarkIssueSeen>(
            AutomationsMarkIssueSeenParams { id, at, app: None },
            cx,
        );
        cx.spawn(async move |view, cx| {
            if let Err(error) = request.await {
                let _gone = view.update(cx, |view, cx| view.report(problem(error), cx));
            }
        })
        .detach();
    }

    pub fn act(&mut self, action: AutomationAction, cx: &mut Context<Self>) {
        cx.emit(AutomationsEvent::Action(action));
    }

    pub fn toggle_new_menu(&mut self, cx: &mut Context<Self>) {
        self.new_menu = !self.new_menu;
        cx.notify();
    }

    pub fn close_new_menu(&mut self, cx: &mut Context<Self>) {
        self.new_menu = false;
        cx.notify();
    }

    pub fn new_menu_open(&self) -> bool {
        self.new_menu
    }

    pub fn confirming_delete(&self) -> bool {
        self.confirm_delete.is_some()
    }

    pub(super) fn delete_focus(&self) -> Option<&minicode_ui::modal::ModalFocus> {
        self.confirm_delete.as_ref()
    }

    pub fn reveal_since(&self) -> Option<Instant> {
        self.reveal_since
    }

    pub fn fix_delivery(&mut self, cx: &mut Context<Self>) {
        self.set_tab(EditorTab::Settings, cx);
        self.reveal_since = Some(cx.background_executor().now());
        self.pending_reveal = true;
        self._reveal = Some(cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(minicode_ui::reveal_light::REVEAL_LIGHT)
                .await;
            let _gone = view.update(cx, |view, cx| {
                view.reveal_since = None;
                view.pending_reveal = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn scroll_to_delivery(&mut self) {
        self.pending_reveal = false;
        let Some(target) = self.delivery_slot.bounds() else {
            return;
        };
        let scroll = &self.detail_scroll;
        let offset = scroll.offset();
        let delta = target.center().y - scroll.bounds().center().y;
        scroll.set_offset(gpui::point(
            offset.x,
            (offset.y - delta).clamp(-scroll.max_offset().y, gpui::px(0.)),
        ));
    }

    pub fn select(&mut self, id: &str, cx: &mut Context<Self>) {
        self.forget_copied_unless(id);
        self.confirm_delete = None;
        self.selected = Some(id.to_owned());
        self.error = None;
        self.picker_open = false;
        self.editor = None;
        self.selection_changed(cx);
    }

    fn selection_changed(&mut self, cx: &mut Context<Self>) {
        cx.set_global(RememberedAutomation(self.selected.clone()));
        self.load_runs(cx);
        self.sync_editor(cx);
        self.mark_seen(cx);
        cx.notify();
    }

    fn load_runs(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            self.runs.clear();
            self._runs = None;
            return;
        };
        let request = self.machine.request::<AutomationsRunsList>(
            AutomationIdParams {
                id: id.clone(),
                app: None,
            },
            cx,
        );
        self._runs = Some(cx.spawn(async move |view, cx| {
            let runs = request.await;
            let _gone = view.update(cx, |view, cx| {
                match runs {
                    Ok(runs) => {
                        view.uncertain.retain(|uncertain| *uncertain != id);
                        view.runs = runs;
                    }
                    Err(_) => view.runs.clear(),
                }
                cx.notify();
            });
        }));
    }

    fn save(&mut self, change: impl FnOnce(&mut Automation), id: &str, cx: &mut Context<Self>) {
        let Some(mut automation) = self
            .rows
            .as_ref()
            .and_then(|rows| rows.iter().find(|row| row.definition.id == id))
            .cloned()
        else {
            return;
        };
        change(&mut automation);
        let triggers = automation.definition.triggers.clone();
        apply_triggers(&mut automation.definition, triggers);
        let request = self.machine.request::<AutomationsUpsert>(
            AutomationsUpsertParams {
                automation: automation.definition,
                must_exist: true,
                app: None,
            },
            cx,
        );
        cx.spawn(async move |view, cx| {
            let result = request.await;
            let _gone = view.update(cx, |view, cx| {
                if matches!(&result, Err(minicode_connection::link::CommandError::Server(error)) if error.reason.as_deref() == Some("automation_not_found")) {
                    view._feed = Self::follow(view.machine.clone(), cx);
                }
                view.error = match result {
                    Ok(_) => None,
                    Err(error) => Some(problem(error)),
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool, cx: &mut Context<Self>) {
        self.save(|automation| automation.definition.enabled = enabled, id, cx);
    }

    pub fn ask_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_delete = self.selected().is_some().then(|| {
            let focus = minicode_ui::modal::ModalFocus::new(cx);
            focus.focus(window, cx);
            focus
        });
        cx.notify();
    }

    pub fn cancel_delete(&mut self, cx: &mut Context<Self>) {
        self.confirm_delete = None;
        cx.notify();
    }

    pub fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        self.confirm_delete = None;
        if let Some(id) = self.selected.clone() {
            self.delete(id, cx);
        }
        cx.notify();
    }

    fn delete(&mut self, id: String, cx: &mut Context<Self>) {
        let request = self
            .machine
            .request::<AutomationsDelete>(AutomationIdParams { id, app: None }, cx);
        cx.spawn(async move |view, cx| {
            let result = request.await;
            let _gone = view.update(cx, |view, cx| {
                match result {
                    Ok(_) => {
                        view.selected = None;
                        view.editor = None;
                        view.error = None;
                        cx.set_global(RememberedAutomation(None));
                    }
                    Err(error) => view.error = Some(problem(error)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn forget_copied_unless(&mut self, id: &str) {
        if self.selected.as_deref() != Some(id) {
            self.copied = false;
            self._copied = None;
        }
    }

    pub fn copy_id(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(id));
        self.copied = true;
        cx.notify();
        self._copied = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            let _gone = view.update(cx, |view, cx| {
                view.copied = false;
                cx.notify();
            });
        }));
    }

    pub fn report(&mut self, error: String, cx: &mut Context<Self>) {
        self.error = Some(error);
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn set_test_runs(&mut self, runs: Vec<AutomationRun>, cx: &mut Context<Self>) {
        self._runs = None;
        self.runs = runs;
        cx.notify();
    }
}

#[cfg(test)]
mod editor_tests;
#[cfg(test)]
mod tests;
