use std::cell::RefCell;
#[cfg(test)]
mod control_tests;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight, IntoElement,
    ParentElement, Pixels, Render, Role, SharedString, StyleRefinement, Styled, Subscription,
    Window, div, prelude::*, px,
};
use minicode_app_client::rules::agent_tree::ActiveAgentCounts;
use minicode_connection::minicode_protocol::checkpoints::CheckpointFile;
use minicode_connection::minicode_protocol::git::GitFileStatus;
use minicode_connection::minicode_protocol::sessions::{
    SessionAddObjectiveParams, SessionObjective, SessionRemoveObjectiveParams,
    SessionUpdateObjectiveParams, SessionsAddObjective, SessionsRemoveObjective,
    SessionsUpdateObjective,
};
use minicode_theme::{MOTION, RADIUS_DESKTOP, Theme};
use minicode_ui::code_block::CodePath;
use minicode_ui::field::Field;
use minicode_ui::file_icon::file_type_icon;
use minicode_ui::glass_pill::{glass_pill, glass_pill_button};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::motion::{self, CubicBezier, Rate};
use minicode_ui::tooltip::tooltip;
use minicode_ui::{IconButton, theme};

use crate::new_session::NewSession;
use crate::objective_editor::{
    EDIT_OBJECTIVE, Known, KnownObjective, NEW_OBJECTIVE, ObjectiveEditor, ObjectiveEditorEvent,
};
use crate::session_review::{change_path, diff_counts};
use crate::session_view::jobs::ActiveJobs;
use crate::session_view::{SessionEvent, SessionView};
use minicode_ui::type_scale::{PX_10, PX_11, PX_12, TextStep, TypeScaled};

pub use minicode_app_core::controls::{CONTROLS_RIGHT, CONTROLS_TOP};
pub const MIN_WIDTH: f32 = 340.;
pub const DEFAULT_WIDTH: f32 = 400.;
const MAX_WIDTH: f32 = 960.;
const MAX_SHARE: f32 = 0.62;
const NARROW: f32 = 950.;
const TAB_HEIGHT: f32 = 24.;
const TAB_TEXT: TextStep = PX_12;
const ICON: f32 = 14.;
const ROW_TEXT: TextStep = PX_12;
const ROW_LINE: f32 = 20.;
const OBJECTIVE_CLAMP: usize = 3;

pub const SHOW_OVERVIEW: &str = "Show overview";
pub const HIDE_OVERVIEW: &str = "Hide overview";
pub const DELETE_OBJECTIVE: &str = "Delete objective";
pub const CLOSE_OVERVIEW: &str = "Close overview";
pub const REVIEW_ALL_CHANGES: &str = "Review all changes";
const CHANGE_ROW: f32 = 32.;
const META_TEXT: TextStep = PX_11;
const CHANGE_ICON: f32 = 15.;

pub(crate) mod agents;
pub(crate) mod automations;
mod change_rows;
pub(crate) mod changes;
mod jobs;
mod objectives;
pub(crate) mod side_panel;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Objectives,
    Automations,
    Agents,
    Jobs,
    Changes,
}

pub const SECTIONS: [Section; 5] = [
    Section::Objectives,
    Section::Automations,
    Section::Agents,
    Section::Jobs,
    Section::Changes,
];

impl Section {
    pub fn label(self) -> &'static str {
        match self {
            Section::Objectives => "Objectives",
            Section::Automations => "Automations",
            Section::Agents => "Agents",
            Section::Jobs => "Jobs",
            Section::Changes => "Changes",
        }
    }

    fn icon(self) -> HugeIcon {
        match self {
            Section::Objectives => HugeIcon::Target,
            Section::Automations => minicode_ui::icon::AUTOMATION_ICON,
            Section::Agents => HugeIcon::Bot,
            Section::Jobs => crate::jobs::JOBS_ICON,
            Section::Changes => HugeIcon::FileDiff,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Section::Objectives => "objectives",
            Section::Automations => "automations",
            Section::Agents => "agents",
            Section::Jobs => "jobs",
            Section::Changes => "changes",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub objectives: usize,
    pub automations: usize,
    pub agents: usize,
    pub jobs: usize,
    pub changes: usize,
}

impl Counts {
    pub fn of(&self, section: Section) -> usize {
        match section {
            Section::Objectives => self.objectives,
            Section::Automations => self.automations,
            Section::Agents => self.agents,
            Section::Jobs => self.jobs,
            Section::Changes => self.changes,
        }
    }

    pub fn non_empty(&self) -> Vec<Section> {
        SECTIONS
            .into_iter()
            .filter(|section| self.of(*section) > 0)
            .collect()
    }

    pub fn tabs(&self) -> Vec<Section> {
        SECTIONS
            .into_iter()
            .filter(|section| *section == Section::Objectives || self.of(*section) > 0)
            .collect()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Active {
    pub agents: ActiveAgentCounts,
    pub jobs: ActiveJobs,
}

impl Active {
    fn of(self, section: Section) -> usize {
        match section {
            Section::Agents => self.agents.total() as usize,
            Section::Jobs => self.jobs.total(),
            _ => 0,
        }
    }

    fn breakdown(self, section: Section) -> Option<String> {
        match section {
            Section::Agents => self.agents.breakdown(),
            Section::Jobs => self.jobs.breakdown(),
            _ => None,
        }
    }

    fn summary(self) -> Option<String> {
        let parts: Vec<String> = SECTIONS
            .into_iter()
            .filter_map(|section| self.breakdown(section))
            .collect();
        (!parts.is_empty()).then(|| parts.join(" \u{b7} "))
    }
}

pub type Run = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub(crate) struct Tool {
    id: SharedString,
    button: IconButton,
}

impl RenderOnce for Tool {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let selector = self.id.to_string();
        div()
            .flex_none()
            .debug_selector(move || selector)
            .child(self.button)
    }
}

impl Tool {
    pub(crate) fn on_click(
        self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            button: self.button.on_click(handler),
            ..self
        }
    }
}

pub use changes::changed_files;
pub(crate) use changes::store_changes;
use minicode_ui::a11y::Named;
use minicode_ui::focus::Reachable;
use objectives::Editing;

pub(crate) fn tool(
    id: impl Into<SharedString>,
    icon: HugeIcon,
    label: impl Into<SharedString>,
) -> Tool {
    let id = id.into();
    Tool {
        button: IconButton::new(id.clone(), icon, px(ICON), label),
        id,
    }
}

pub fn overview_button(
    theme: &Theme,
    open: bool,
    counts: &Counts,
    active: Active,
    toggle: Run,
    cx: &App,
) -> AnyElement {
    let sections = counts.non_empty();
    let label = if open { HIDE_OVERVIEW } else { SHOW_OVERVIEW };
    let breakdown = active.summary();
    let working = breakdown.is_some();
    let tip = breakdown.as_ref().map_or_else(
        || label.to_owned(),
        |breakdown| format!("{label} \u{b7} {breakdown}"),
    );
    let content: Vec<AnyElement> = if sections.is_empty() {
        vec![
            Icon::new(HugeIcon::DashboardSquare, px(ICON), theme.text_secondary).into_any_element(),
        ]
    } else {
        sections
            .into_iter()
            .map(|section| {
                let running = active.of(section);
                let live = running > 0;
                let ink = if live {
                    theme.working
                } else {
                    theme.text_secondary
                };
                let total = counts.of(section);
                let selector = format!("overview-count-{}", section.key());
                div()
                    .debug_selector(move || selector.clone())
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_color(theme.text_secondary)
                    .child(Icon::new(section.icon(), px(ICON), ink))
                    .child(
                        div()
                            .flex()
                            .font_weight(FontWeight::MEDIUM)
                            .when(live, |count| {
                                count
                                    .child(div().text_color(ink).child(running.to_string()))
                                    .child("/")
                            })
                            .child(total.to_string()),
                    )
                    .into_any_element()
            })
            .collect()
    };
    let button = glass_pill_button("overview-toggle", true, cx)
        .children(minicode_ui::locator::locator(
            cx,
            minicode_ui::locator::Target::Press,
            Some("overview-toggle".into()),
            label.into(),
        ))
        .debug_selector(|| "overview-toggle".to_owned())
        .named(Role::Button, label)
        .when_some(breakdown, |button, breakdown| {
            button.aria_description(breakdown)
        })
        .tooltip(tooltip(tip))
        .gap(px(10.))
        .px(px(8.))
        .when(open, |button| {
            button.bg(theme.fill_selected).text_color(theme.text)
        })
        .on_click(move |_, window, cx| toggle(window, cx))
        .children(content);
    glass_pill("overview-pill", working, button, cx).into_any_element()
}

#[derive(Default)]
struct TabLabels {
    widths: Rc<RefCell<HashMap<Section, Pixels>>>,
    shown: Option<Section>,
    from: Option<(Section, Instant)>,
}

impl TabLabels {
    fn openness(
        &mut self,
        shown: Section,
        now: Instant,
        still: bool,
    ) -> impl Fn(Section) -> f32 + use<> {
        if self.shown != Some(shown) {
            self.from = self.shown.filter(|_| !still).map(|from| (from, now));
            self.shown = Some(shown);
        }
        let [x1, y1, x2, y2] = MOTION.ease;
        let progress = self.from.map(|(from, started)| {
            let elapsed = now.saturating_duration_since(started).as_secs_f32();
            (
                from,
                CubicBezier::new(x1, y1, x2, y2).at(elapsed / MOTION.base.as_secs_f32()),
            )
        });
        if progress.is_some_and(|(_, eased)| eased >= 1.) {
            self.from = None;
        }
        move |section| match progress {
            Some((_, eased)) if section == shown => eased,
            Some((from, eased)) if section == from => 1. - eased,
            _ if section == shown => 1.,
            _ => 0.,
        }
    }

    fn moving(&self) -> bool {
        self.from.is_some()
    }
}

pub struct SessionOverview {
    open: bool,
    tab_id: Option<String>,
    panel: side_panel::SidePanel,
    selected: Section,
    error: Option<String>,
    view: Option<Entity<SessionView>>,
    draft: Option<Entity<NewSession>>,
    _observed: Option<Subscription>,
    editor: Option<Editing>,
    focus: FocusHandle,
    agents: agents::AgentPane,
    labels: TabLabels,
    changes: changes::ChangesRead,
}

pub struct Visibility {
    pub tab_id: String,
    pub open: bool,
}

impl gpui::EventEmitter<Visibility> for SessionOverview {}

impl SessionOverview {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            open: false,
            tab_id: None,
            panel: side_panel::SidePanel::default(),
            selected: Section::Agents,
            error: None,
            view: None,
            draft: None,
            _observed: None,
            editor: None,
            focus: cx.focus_handle(),
            agents: agents::AgentPane::new(cx),
            labels: TabLabels::default(),
            changes: changes::ChangesRead::default(),
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub(crate) fn blocks_focus_chat(&self, window: &Window, cx: &App) -> bool {
        self.open
            && (self.panel.placement(window).overlay || self.focus.contains_focused(window, cx))
    }

    pub fn slot(&self, window: &Window) -> Option<StyleRefinement> {
        if !self.open || (self.view.is_none() && self.draft.is_none()) {
            return None;
        }
        let placement = self.panel.placement(window);
        let slot = StyleRefinement::default()
            .w(placement.width)
            .h_full()
            .flex_none();
        Some(if placement.overlay {
            slot.absolute().top_0().bottom_0().right_0()
        } else {
            slot.relative()
        })
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        self.set_open(!self.open, cx);
    }

    pub fn selected(&self) -> Section {
        self.selected
    }

    pub fn show_section(&mut self, section: Section, cx: &mut Context<Self>) {
        self.select(section, cx);
        self.set_open(true, cx);
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.set_open(false, cx);
    }

    fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.sync_open(open, cx);
        if let Some(tab_id) = &self.tab_id {
            cx.emit(Visibility {
                tab_id: tab_id.clone(),
                open,
            });
        }
    }

    fn sync_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.open = open;
        if let Some(view) = &self.view {
            view.update(cx, |view, cx| view.set_overview_open(open, cx));
        }
        if let Some(draft) = &self.draft {
            draft.update(cx, |draft, cx| draft.set_overview_open(open, cx));
        }
        cx.notify();
    }

    pub fn show(
        &mut self,
        view: Option<Entity<SessionView>>,
        draft: Option<Entity<NewSession>>,
        tab: Option<(&str, bool)>,
        cx: &mut Context<Self>,
    ) {
        self.tab_id = tab.map(|(id, _)| id.to_owned());
        let open = tab.is_some_and(|(_, open)| open);
        let draft = draft.filter(|_| view.is_none());
        if self.view.as_ref().map(Entity::entity_id) == view.as_ref().map(Entity::entity_id)
            && self.draft.as_ref().map(Entity::entity_id) == draft.as_ref().map(Entity::entity_id)
        {
            if self.open != open {
                self.sync_open(open, cx);
            }
            return;
        }
        self.error = None;
        self.editor = None;
        self.agents.reset();
        self.changes.clear();
        self._observed = match (&view, &draft) {
            (Some(view), _) => Some(cx.observe(view, |overview, view, cx| {
                overview.changes.sync(&view, cx);
                overview.sync_tickers(cx);
                if overview.open {
                    cx.notify()
                }
            })),
            (None, Some(draft)) => Some(cx.observe(
                &draft.read(cx).composer().clone(),
                |overview, _, cx| {
                    if overview.open {
                        cx.notify()
                    }
                },
            )),
            (None, None) => None,
        };
        if let Some(view) = &view {
            self.changes.sync(view, cx);
        }
        self.view = view;
        self.draft = draft;
        self.sync_tickers(cx);
        self.sync_open(open, cx);
    }

    pub fn editor_field(&self, cx: &App) -> Option<Entity<Field>> {
        self.editor
            .as_ref()
            .map(|editing| editing.editor.read(cx).field())
    }

    pub fn width(&self) -> Pixels {
        self.panel.width()
    }

    pub fn share_room(&mut self, room: side_panel::PaneRoom) {
        self.panel.share_room(room);
    }

    pub fn counts(view: &SessionView, cx: &App) -> Counts {
        Counts {
            objectives: view.live().value().map_or(0, |host| host.objectives.len()),
            automations: view.linked_automations(cx).len(),
            changes: changed_files(view, cx).1.len(),
            agents: agents::agent_count(view),
            jobs: view.jobs().read(cx).rows().len(),
        }
    }

    pub fn active(view: &SessionView, cx: &App) -> Active {
        Active {
            agents: agents::active_agents(view),
            jobs: view.jobs().read(cx).active(),
        }
    }

    fn emit(&self, event: SessionEvent, cx: &mut Context<Self>) {
        if let Some(view) = &self.view {
            view.update(cx, |_, cx| cx.emit(event));
        }
    }

    fn select(&mut self, section: Section, cx: &mut Context<Self>) {
        self.selected = section;
        cx.notify();
    }

    fn render_tabs(
        &mut self,
        tabs: &[Section],
        shown: Section,
        counts: &Counts,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self
            .view
            .as_ref()
            .map_or_else(Active::default, |view| Self::active(view.read(cx), cx));
        let still = motion::still(cx).is_some();
        let openness = self
            .labels
            .openness(shown, cx.background_executor().now(), still);
        if self.labels.moving() {
            let _moving = motion::request(Rate::Smooth, window, cx);
        }
        let widths = self.labels.widths.clone();
        let attention = self.view.as_ref().is_some_and(|view| {
            automations::needs_attention(&view.read(cx).linked_automations(cx))
        });
        div()
            .ml(px(-8.))
            .flex()
            .items_center()
            .gap(px(2.))
            .children(tabs.iter().map(|&section| {
                let selected = section == shown;
                let count = counts.of(section);
                let running = active.of(section);
                let selector = format!("overview-tab-{}", section.key());
                let icon = Icon::new(
                    section.icon(),
                    px(ICON),
                    if selected {
                        theme.text
                    } else {
                        theme.text_tertiary
                    },
                );
                let dot = match section {
                    Section::Changes => Some(theme.text),
                    Section::Automations if attention => Some(theme.needs),
                    _ => None,
                };
                let lead = if let Some(dot) = dot.filter(|_| !selected) {
                    div()
                        .relative()
                        .flex_none()
                        .child(icon)
                        .child(
                            div()
                                .absolute()
                                .top(px(-2.))
                                .left(px(10.))
                                .size(px(6.))
                                .rounded_full()
                                .bg(dot),
                        )
                        .into_any_element()
                } else if !selected && running > 0 {
                    let selector = format!("overview-tab-running-{}", section.key());
                    div()
                        .debug_selector(move || selector.clone())
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(4.))
                        .text_color(theme.working)
                        .child(
                            div()
                                .text_step(META_TEXT)
                                .font_weight(FontWeight::MEDIUM)
                                .child(running.to_string()),
                        )
                        .child(Icon::new(section.icon(), px(ICON), theme.working))
                        .into_any_element()
                } else {
                    icon.into_any_element()
                };
                let (hover, hover_ink) = (theme.fill_subtle, theme.text_secondary);
                let tab_breakdown = active.breakdown(section);
                let tab_tip = tab_breakdown.as_ref().map_or_else(
                    || section.label().to_owned(),
                    |breakdown| format!("{} \u{b7} {breakdown}", section.label()),
                );
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .relative()
                    .children(minicode_ui::locator::locator(
                        cx,
                        minicode_ui::locator::Target::Press,
                        Some(format!("overview-tab-{}", section.key()).into()),
                        section.label().into(),
                    ))
                    .named(gpui::Role::Tab, section.label())
                    .aria_selected(selected)
                    .reachable(minicode_ui::focus::minicode_outline(theme))
                    .when_some(tab_breakdown, |tab, breakdown| {
                        tab.aria_description(breakdown)
                    })
                    .tooltip(tooltip(tab_tip))
                    .flex()
                    .h(px(TAB_HEIGHT))
                    .items_center()
                    .rounded(RADIUS_DESKTOP.sm)
                    .px(px(8.))
                    .text_step(TAB_TEXT)
                    .cursor_pointer()
                    .when(selected, |tab| {
                        tab.bg(theme.fill_hover).text_color(theme.text)
                    })
                    .when(!selected, |tab| {
                        tab.text_color(theme.text_tertiary)
                            .hover(move |style| style.bg(hover).text_color(hover_ink))
                    })
                    .on_click(cx.listener(move |overview, _: &ClickEvent, _, cx| {
                        overview.select(section, cx)
                    }))
                    .child(lead)
                    .child({
                        let open = openness(section);
                        let natural = widths.borrow().get(&section).copied();
                        let measured = widths.clone();
                        let label_selector = format!("overview-tab-label-{}", section.key());
                        div()
                            .debug_selector(move || label_selector.clone())
                            .flex()
                            .flex_none()
                            .overflow_hidden()
                            .opacity(open)
                            .when_some(natural.filter(|_| open < 1.), |clip, natural| {
                                clip.w(natural * open)
                            })
                            .when(natural.is_none() && open < 1., |clip| clip.w(px(0.)))
                            .on_children_prepainted(move |bounds, _, _| {
                                if let Some(label) = bounds.first() {
                                    measured.borrow_mut().insert(section, label.size.width);
                                }
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(px(6.))
                                    .whitespace_nowrap()
                                    .child(div().pl(px(6.)).child(section.label()))
                                    .when(count > 0, |label| {
                                        label.child(
                                            div()
                                                .min_w(px(16.))
                                                .rounded(RADIUS_DESKTOP.xs)
                                                .bg(theme.text)
                                                .px(px(4.))
                                                .text_center()
                                                .text_step(PX_10)
                                                .font_weight(FontWeight::MEDIUM)
                                                .line_height(px(16.))
                                                .text_color(theme.bg)
                                                .child(count.to_string()),
                                        )
                                    }),
                            )
                    })
            }))
    }
}

fn panel_of(overview: &mut SessionOverview) -> &mut side_panel::SidePanel {
    &mut overview.panel
}

impl Focusable for SessionOverview {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SessionOverview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open || (self.view.is_none() && self.draft.is_none()) {
            return div().into_any_element();
        }
        let view = self.view.clone();
        let theme = *theme(cx);
        let objectives = self.objectives(cx);
        let counts = match &view {
            Some(view) => Self::counts(view.read(cx), cx),
            None => Counts {
                objectives: objectives.len(),
                ..Counts::default()
            },
        };
        let (cwd, files) = match &view {
            Some(view) => changed_files(view.read(cx), cx),
            None => (String::new(), Vec::new()),
        };
        let tabs = counts.tabs();
        let shown = tabs
            .iter()
            .copied()
            .find(|section| *section == self.selected)
            .unwrap_or(tabs[0]);
        let actions = side_panel::actions()
            .when(shown == Section::Objectives, |actions| {
                actions.child(
                    tool("overview-new-objective", HugeIcon::Plus, NEW_OBJECTIVE).on_click(
                        cx.listener(|overview, _, window, cx| {
                            overview.edit_objective(None, window, cx)
                        }),
                    ),
                )
            })
            .when(shown == Section::Changes, |actions| {
                let cwd = cwd.clone();
                actions.child(
                    tool(
                        "overview-review-all",
                        HugeIcon::GitCompare,
                        REVIEW_ALL_CHANGES,
                    )
                    .on_click(cx.listener(move |overview, _, _, cx| {
                        overview.emit(
                            SessionEvent::OpenSessionChanges {
                                cwd: cwd.clone(),
                                path: None,
                            },
                            cx,
                        )
                    })),
                )
            })
            .child(
                tool("overview-close", HugeIcon::X, CLOSE_OVERVIEW)
                    .on_click(cx.listener(|overview, _, _, cx| overview.close(cx))),
            );
        let header = side_panel::header(
            self.render_tabs(&tabs, shown, &counts, &theme, window, cx)
                .into_any_element(),
            actions,
            &theme,
        );
        let error = self.error.clone().map(|error| {
            div()
                .id("overview-error")
                .role(Role::Alert)
                .debug_selector(|| "overview-error".to_owned())
                .px(px(8.))
                .py(px(8.))
                .text_step(PX_12)
                .text_color(theme.failed)
                .child(error)
        });
        let body = div()
            .id("overview-body")
            .relative()
            .children(
                (shown == Section::Agents)
                    .then(|| minicode_ui::locator::surface(cx, "overview-agents", "Agents"))
                    .flatten(),
            )
            .debug_selector(move || format!("overview-section-{}", shown.key()))
            .named(Role::TabPanel, shown.label())
            .min_h_0()
            .flex_1()
            .overflow_y_scroll()
            .px(px(8.))
            .py(px(8.))
            .children(error)
            .when(shown == Section::Objectives, |body| {
                body.child(self.render_objectives(&objectives, &theme, window, cx))
            })
            .when(shown == Section::Changes, |body| {
                body.child(self.render_changes(&cwd, &files, &theme, window, cx))
            })
            .when_some(view.filter(|_| shown == Section::Agents), |body, view| {
                body.child(self.render_agents(&view, &theme, window, cx))
            })
            .when_some(
                self.view.as_ref().filter(|_| shown == Section::Jobs),
                |body, view| body.child(self.render_jobs(view, cx)),
            )
            .when_some(
                self.view.clone().filter(|_| shown == Section::Automations),
                |body, view| body.child(self.render_automations(&view, &theme, cx)),
            );
        let editor = self.editor.as_ref().map(|editing| editing.editor.clone());
        self.panel
            .frame(
                side_panel::Sash {
                    id: "overview-resize",
                    label: "Resize session overview",
                },
                &theme,
                window,
                cx,
                panel_of,
            )
            .id("session-overview")
            .children(minicode_ui::locator::surface(
                cx,
                "session-overview",
                "Session overview",
            ))
            .debug_selector(|| "session-overview".to_owned())
            .named(Role::Group, "Session overview")
            .track_focus(&self.focus)
            .child(header)
            .child(body)
            .children(editor)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn under_reduced_motion_a_switched_tab_label_opens_at_once() {
        let now = Instant::now();
        let mut moving = TabLabels::default();
        let _ = moving.openness(Section::Objectives, now, false);
        let open = moving.openness(Section::Agents, now, false);
        assert!(moving.moving());
        assert!(open(Section::Agents) < 1.);
        let mut still = TabLabels::default();
        let _ = still.openness(Section::Objectives, now, true);
        let open = still.openness(Section::Agents, now, true);
        assert!(!still.moving());
        assert_eq!((open(Section::Agents), open(Section::Objectives)), (1., 0.));
    }

    #[test]
    fn objectives_always_have_a_tab_and_other_sections_only_when_they_hold_something() {
        let counts = Counts {
            changes: 2,
            ..Counts::default()
        };
        assert_eq!(counts.tabs(), [Section::Objectives, Section::Changes]);
        assert_eq!(counts.non_empty(), [Section::Changes]);
    }
}
