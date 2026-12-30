use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    IntoElement, KeyDownEvent, ParentElement, Render, SharedString, Styled, Subscription, Window,
    div, prelude::*, px,
};
use minicode_app_client::rules::paths::{pretty_parent, project_name};
use minicode_app_client::rules::workspace_tabs::same_project_path;
use minicode_display::paths::looks_like_project;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::field::{Field, FieldEvent, FieldKind};
use minicode_ui::focus::{ButtonFocus, Reachable, TracksButton, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::popover::{Align, Anchor, AnchorSlot, Popover, PopoverOptions, Side};
use minicode_ui::theme::theme;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

mod plain;
mod popover;
mod reorder;

use crate::project_appearance::{MarkPlace, project_mark};
use crate::rail::ProjectMark;
use minicode_files::project_menu::ProjectMenu;
use minicode_ui::a11y::Named;
use minicode_ui::font::mono_family;
use minicode_ui::type_scale::{PX_11, PX_12, TextStep, TypeScaled};

const POPOVER_GAP: f32 = 4.;
const POPOVER_WIDTH: f32 = 286.;
const POPOVER_MAX: f32 = 380.;
const ROW_HEIGHT: f32 = 30.;
const TRIGGER_HEIGHT: f32 = 26.;
const TRIGGER_COMPACT: f32 = 32.;
const TRIGGER_GAP: f32 = 6.;
const TRIGGER_PAD: f32 = 8.;
const TRIGGER_TEXT: TextStep = PX_12;
const TRIGGER_MARK: f32 = 12.;
const TRIGGER_MARK_COMPACT: f32 = 14.;
pub(crate) const SEGMENT_MARK: f32 = 14.;
const SEGMENT_HEIGHT: f32 = 24.;
const SEGMENT_PAD: f32 = 6.;
const SEGMENT_MAX: f32 = 176.;
const CHEVRON: f32 = 12.;
const PARENT_TEXT: TextStep = PX_11;
const PARENT_MAX: f32 = 112.;
const CHOOSE: &str = "Choose project";
const SEARCH_PLACEHOLDER: &str = "Search projects...";
const NO_PROJECTS: &str = "No projects found";
const NEW_PROJECT: &str = "New project";

pub(crate) fn segment_style<E: Styled + InteractiveElement + FluentBuilder>(
    button: E,
    open: bool,
    theme: &Theme,
) -> E {
    let (fill, hover, ink) = (theme.fill_selected, theme.fill_subtle, theme.text);
    button
        .flex()
        .min_w_0()
        .items_center()
        .h(px(SEGMENT_HEIGHT))
        .max_w(px(SEGMENT_MAX))
        .gap(px(TRIGGER_GAP))
        .px(px(SEGMENT_PAD))
        .rounded(RADIUS_DESKTOP.pill)
        .text_step(TRIGGER_TEXT)
        .text_color(if open { ink } else { theme.text_tertiary })
        .cursor_pointer()
        .when(open, |button| button.bg(fill))
        .when(!open, |button| {
            button.hover(move |button| button.bg(hover).text_color(ink))
        })
}

pub use minicode_app_core::picker_project::{PickerProject, plain_mark};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllRow {
    pub label: String,
    pub selected: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PickerMode {
    #[default]
    Switch,
    Move,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PickerLook {
    #[default]
    Ghost,
    Filled,
    Segment,
    Heading,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectPickerEvent {
    Selected(String),
    All,
    OpenProject,
}

struct WorktreeProjectPicker {
    picker: Entity<ProjectPicker>,
    _picked: Subscription,
}

impl Render for WorktreeProjectPicker {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.picker.clone()
    }
}

pub fn worktree_picker(
    initial: String,
    on_select: minicode_source_control::worktrees::PickProject,
    cx: &mut App,
) -> minicode_source_control::worktrees::WorktreePicker {
    let picker = cx.new(|cx| {
        let mut picker = ProjectPicker::new(initial, cx);
        picker.set_look(PickerLook::Filled, false);
        picker
    });
    let host = cx.new(|cx| {
        let picked = cx.subscribe(&picker, move |_, _, event, cx| {
            if let ProjectPickerEvent::Selected(path) = event {
                on_select(path, cx);
            }
        });
        WorktreeProjectPicker {
            picker: picker.clone(),
            _picked: picked,
        }
    });
    let projects_picker = picker.clone();
    let cwd_picker = picker.clone();
    let label_picker = picker;
    minicode_source_control::worktrees::WorktreePicker {
        view: host.into(),
        set_projects: Rc::new(move |choices, cx| {
            projects_picker.update(cx, |picker, cx| picker.set_projects(choices, cx));
        }),
        set_cwd: Rc::new(move |key, cx| {
            cwd_picker.update(cx, |picker, cx| picker.set_cwd(key, None, cx));
        }),
        display_label: Rc::new(move |cx| label_picker.read(cx).project_display_label(cx)),
    }
}

pub fn project_label(path: &str) -> String {
    let base = path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    if base.is_empty() {
        project_name(path).to_owned()
    } else {
        base.to_owned()
    }
}

fn unregistered(cwd: &str, projects: &[PickerProject]) -> bool {
    looks_like_project(cwd)
        && !projects
            .iter()
            .any(|project| same_project_path(&project.path, cwd))
}

pub fn ordered_projects(
    cwd: &str,
    projects: &[PickerProject],
    current: impl FnOnce() -> PickerProject,
) -> Vec<PickerProject> {
    let mut all = Vec::with_capacity(projects.len() + 1);
    if unregistered(cwd, projects) {
        all.push(current());
    }
    all.extend(projects.iter().filter(|project| project.listed).cloned());
    let (mut first, rest): (Vec<_>, Vec<_>) = all
        .into_iter()
        .partition(|project| same_project_path(&project.path, cwd));
    first.extend(rest);
    first
}

pub fn filter_projects(projects: Vec<PickerProject>, query: &str) -> Vec<PickerProject> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return projects;
    }
    projects
        .into_iter()
        .filter(|project| {
            format!("{}\n{}", project.label, project.path)
                .to_lowercase()
                .contains(&query)
        })
        .collect()
}

type ProjectSource = Rc<dyn Fn(&App) -> Vec<PickerProject>>;
type ContextMenu = Rc<dyn Fn(&str, gpui::Point<gpui::Pixels>, &mut Window, &mut App)>;

enum Projects {
    Snapshot(Vec<PickerProject>),
    Live(ProjectSource),
}

pub struct ProjectPicker {
    cwd: String,
    projects: Projects,
    current_mark: Option<ProjectMark>,
    mode: PickerMode,
    look: PickerLook,
    compact: bool,
    all: Option<AllRow>,
    new_project: bool,
    names_any_folder: bool,
    open: bool,
    active: usize,
    activity: minicode_ui::menu::picker::PickerActivity,
    query: Entity<Field>,
    anchor: AnchorSlot,
    focus: FocusHandle,
    trigger_focus: ButtonFocus,
    project_menu: Entity<ProjectMenu>,
    context_menu: Option<ContextMenu>,
    row_anchors: RefCell<HashMap<String, AnchorSlot>>,
    menu_observer: Option<Subscription>,
    workspace: Option<gpui::WeakEntity<crate::workspace::Workspace>>,
    drag: reorder::ProjectDrag,
    _query: Subscription,
}

impl EventEmitter<ProjectPickerEvent> for ProjectPicker {}

impl Focusable for ProjectPicker {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ProjectPicker {
    pub fn new(cwd: String, cx: &mut Context<ProjectPicker>) -> ProjectPicker {
        let query = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_placeholder(SEARCH_PLACEHOLDER, cx);
            field.set_label("Search projects");
            field
        });
        let typed = cx.subscribe(&query, |picker, _, event, cx| match event {
            FieldEvent::Changed => {
                picker.active = 0;
                cx.notify();
            }
            FieldEvent::Submit => picker.pick_active(cx),
            FieldEvent::SubmitSecondary => {}
        });
        ProjectPicker {
            cwd,
            projects: Projects::Snapshot(Vec::new()),
            current_mark: None,
            mode: PickerMode::Switch,
            look: PickerLook::Ghost,
            compact: false,
            all: None,
            new_project: false,
            names_any_folder: false,
            open: false,
            active: 0,
            activity: Default::default(),
            query,
            anchor: AnchorSlot::default(),
            focus: cx.focus_handle(),
            trigger_focus: ButtonFocus::new(cx),
            project_menu: cx
                .new(|_| ProjectMenu::with_mute(crate::notifications::mute::project_mute_menu())),
            context_menu: None,
            row_anchors: RefCell::new(HashMap::new()),
            menu_observer: None,
            workspace: None,
            drag: Default::default(),
            _query: typed,
        }
    }

    pub fn set_cwd(
        &mut self,
        cwd: String,
        current_mark: Option<ProjectMark>,
        cx: &mut Context<Self>,
    ) {
        self.cwd = cwd;
        self.current_mark = current_mark;
        cx.notify();
    }

    pub fn on_context_menu(
        &mut self,
        handler: impl Fn(&str, gpui::Point<gpui::Pixels>, &mut Window, &mut App) + 'static,
    ) {
        self.context_menu = Some(Rc::new(handler));
    }

    fn open_context_menu(
        &mut self,
        path: &str,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(handler) = self.context_menu.clone() {
            self.close(cx);
            handler(path, at, window, cx);
        } else {
            self.project_menu
                .update(cx, |menu, cx| menu.open(path, at, cx));
        }
    }

    pub fn set_projects(&mut self, projects: Vec<PickerProject>, cx: &mut Context<Self>) {
        self.row_anchors.borrow_mut().clear();
        self.projects = Projects::Snapshot(projects);
        cx.notify();
    }

    pub(crate) fn projects_with(&mut self, source: ProjectSource, cx: &mut Context<Self>) {
        self.projects = Projects::Live(source);
        cx.notify();
    }

    fn projects(&self, cx: &App) -> Cow<'_, [PickerProject]> {
        match &self.projects {
            Projects::Snapshot(projects) => Cow::Borrowed(projects),
            Projects::Live(source) => Cow::Owned(source(cx)),
        }
    }

    pub(crate) fn project_display_label(&self, cx: &App) -> String {
        self.projects(cx)
            .iter()
            .find(|project| same_project_path(&project.path, &self.cwd))
            .map_or_else(|| project_label(&self.cwd), |project| project.label.clone())
    }

    pub fn set_mode(&mut self, mode: PickerMode) {
        self.mode = mode;
    }

    pub fn set_look(&mut self, look: PickerLook, compact: bool) {
        self.look = look;
        self.compact = compact && !matches!(look, PickerLook::Segment | PickerLook::Heading);
    }

    pub fn set_all_row(&mut self, all: Option<AllRow>, cx: &mut Context<Self>) {
        self.all = all;
        cx.notify();
    }

    pub fn offer_new_project(&mut self, offered: bool) {
        self.new_project = offered;
    }

    pub fn name_any_folder(&mut self) {
        self.names_any_folder = true;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    fn current(&self) -> PickerProject {
        PickerProject {
            path: self.cwd.clone(),
            label: project_label(&self.cwd),
            mark: self
                .current_mark
                .clone()
                .unwrap_or_else(|| plain_mark(&self.cwd)),
            listed: false,
        }
    }

    fn shown(&self, cx: &App) -> Vec<PickerProject> {
        filter_projects(self.choices(cx), self.query.read(cx).text())
    }

    fn all_shown(&self, cx: &App) -> bool {
        self.all.is_some() && self.query.read(cx).text().trim().is_empty()
    }

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu_observer.is_none() {
            self.menu_observer =
                Some(
                    cx.observe_in(&self.project_menu, window, |picker, menu, window, cx| {
                        if picker.open && !menu.read(cx).is_active() {
                            window.focus(&picker.query.focus_handle(cx), cx);
                        }
                    }),
                );
        }
        self.workspace = crate::window::workspace_in(window.window_handle(), cx)
            .map(|workspace| workspace.downgrade());
        self.open = true;
        self.active = 0;
        self.query.update(cx, |field, cx| field.set_text("", cx));
        if !self.names_any_folder {
            window.focus(&self.query.focus_handle(cx), cx);
        }
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.drag = Default::default();
        self.active = 0;
        self.query.update(cx, |field, cx| field.set_text("", cx));
        cx.notify();
    }

    fn pick(&mut self, path: String, cx: &mut Context<Self>) {
        self.close(cx);
        if self.mode == PickerMode::Switch || !same_project_path(&path, &self.cwd) {
            cx.emit(ProjectPickerEvent::Selected(path));
        }
    }

    fn pick_all(&mut self, cx: &mut Context<Self>) {
        self.close(cx);
        cx.emit(ProjectPickerEvent::All);
    }

    fn pick_active(&mut self, cx: &mut Context<Self>) {
        let offset = usize::from(self.all_shown(cx));
        if offset == 1 && self.active == 0 {
            self.pick_all(cx);
            return;
        }
        if let Some(project) = self.shown(cx).get(self.active - offset) {
            let path = project.path.clone();
            self.pick(path, cx);
        }
    }

    fn arrow(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let count = self.shown(cx).len() + usize::from(self.all_shown(cx));
        match event.keystroke.key.as_str() {
            "down" if count > 0 => self.active = (self.active + 1) % count,
            "up" if count > 0 => self.active = (self.active + count - 1) % count,
            _ => return,
        }
        self.activity.navigation();
        cx.stop_propagation();
        cx.notify();
    }

    fn trigger(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let segment = self.look == PickerLook::Segment;
        let heading = self.look == PickerLook::Heading;
        let hero = self.names_any_folder && !segment;
        let projects = self.projects(cx);
        let all_selected = self.all.as_ref().is_some_and(|all| all.selected);
        let in_project = self.names_any_folder || looks_like_project(&self.cwd);
        let label = if all_selected {
            self.all
                .as_ref()
                .map(|all| all.label.clone())
                .unwrap_or_default()
        } else if in_project {
            projects
                .iter()
                .find(|project| same_project_path(&project.path, &self.cwd))
                .map_or_else(|| project_label(&self.cwd), |project| project.label.clone())
        } else {
            CHOOSE.to_owned()
        };
        let mark_side = px(if self.compact {
            TRIGGER_MARK_COMPACT
        } else {
            TRIGGER_MARK
        });
        let (fill, ink, hover_fill, hover_ink) = match (self.open, self.look) {
            (true, _) => (Some(theme.fill_selected), theme.text, None, theme.text),
            (false, PickerLook::Filled) => (
                Some(if self.names_any_folder {
                    theme.fill_hover
                } else {
                    theme.fill_control
                }),
                theme.text,
                Some(if self.names_any_folder {
                    theme.fill_selected
                } else {
                    theme.fill_strong
                }),
                theme.text,
            ),
            (false, PickerLook::Ghost | PickerLook::Segment | PickerLook::Heading) => (
                None,
                theme.text_tertiary,
                Some(theme.fill_subtle),
                theme.text,
            ),
        };
        let mark: Option<AnyElement> = if all_selected {
            Some(Icon::new(HugeIcon::Folder, mark_side, theme.text_tertiary).into_any_element())
        } else if in_project {
            let mark = self
                .current_mark
                .clone()
                .or_else(|| {
                    projects
                        .iter()
                        .find(|project| same_project_path(&project.path, &self.cwd))
                        .map(|project| project.mark.clone())
                })
                .unwrap_or_else(|| plain_mark(&self.cwd));
            project_mark(
                &mark,
                if self.names_any_folder {
                    px(if heading { 18. } else { SEGMENT_MARK })
                } else {
                    mark_side
                },
                if segment {
                    MarkPlace::Segment(ink)
                } else {
                    MarkPlace::Leading
                },
                cx,
            )
        } else {
            None
        };
        let secondary = theme.text_secondary;
        let tertiary = theme.text_tertiary;
        let open = self.open;
        div()
            .id("project-picker")
            .debug_selector(|| "project-picker".to_owned())
            .named(gpui::Role::Button, self.trigger_name(&label, in_project))
            .relative()
            .children(minicode_ui::locator::locator(
                cx,
                minicode_ui::locator::Target::Press,
                Some("project-picker".into()),
                self.trigger_name(&label, in_project).into(),
            ))
            .aria_expanded(self.open)
            .track_button(&self.trigger_focus)
            .focus_visible(move |style| style.outline(px(2.), px(0.), theme.accent))
            .on_key_down(cx.listener(|picker, event: &KeyDownEvent, window, cx| {
                if !picker.open && event.keystroke.key == "down" {
                    picker.activity.navigation();
                    picker.open(window, cx);
                    cx.stop_propagation();
                }
            }))
            .flex()
            .min_w_0()
            .items_center()
            .rounded(if segment {
                RADIUS_DESKTOP.pill
            } else if self.names_any_folder {
                RADIUS_DESKTOP.md
            } else {
                RADIUS_DESKTOP.sm
            })
            .text_step(if hero {
                minicode_ui::type_scale::PX_18
            } else {
                TRIGGER_TEXT
            })
            .text_color(ink)
            .cursor_pointer()
            .map(|button| {
                if self.compact {
                    button.size(px(TRIGGER_COMPACT)).justify_center()
                } else if heading {
                    button.h(px(32.)).max_w(px(360.)).gap(px(TRIGGER_GAP))
                } else if segment {
                    button
                } else {
                    button
                        .h(px(if self.names_any_folder {
                            32.
                        } else {
                            TRIGGER_HEIGHT
                        }))
                        .gap(px(TRIGGER_GAP))
                        .px(px(TRIGGER_PAD))
                }
            })
            .when_some(fill.filter(|_| !segment), |button, fill| button.bg(fill))
            .when_some(
                hover_fill.filter(|_| !segment),
                move |button, hover_fill| {
                    button.hover(move |button| button.bg(hover_fill).text_color(hover_ink))
                },
            )
            .when(segment, |button| segment_style(button, open, theme))
            .child(self.anchor.probe())
            .children(mark.map(|mark| {
                div()
                    .flex_none()
                    .debug_selector(|| "project-picker-mark".to_owned())
                    .child(mark)
            }))
            .when(!self.compact, |button| {
                button
                    .child(
                        div()
                            .debug_selector({
                                let label = label.clone();
                                move || format!("project-picker-label-{label}")
                            })
                            .min_w_0()
                            .truncate()
                            .when(!self.names_any_folder && !segment, |label| {
                                label.font_weight(FontWeight::MEDIUM)
                            })
                            .text_color(if segment {
                                ink
                            } else if self.names_any_folder {
                                theme.text
                            } else {
                                secondary
                            })
                            .child(label),
                    )
                    .when(!self.names_any_folder && !segment, |button| {
                        button.child(Icon::new(
                            if open {
                                HugeIcon::ChevronUp
                            } else {
                                HugeIcon::ChevronDown
                            },
                            px(CHEVRON),
                            tertiary,
                        ))
                    })
            })
            .on_click(cx.listener(|picker, event, window, cx| {
                picker.activity.from_click(event);
                if picker.open {
                    picker.close(cx);
                } else {
                    picker.open(window, cx);
                }
            }))
    }
}

impl Render for ProjectPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_drag(cx);
        self.settle_drag(window, cx);
        let theme = *theme(cx);
        let trigger = self.trigger(&theme, cx);
        let popover = (self.open && !self.names_any_folder).then(|| self.popover(&theme, cx));
        let plain = (self.open && self.names_any_folder).then(|| self.plain_menu(cx));
        div()
            .track_focus(&self.focus)
            .on_key_down(minicode_ui::focus::traverse)
            .relative()
            .flex()
            .h_full()
            .min_w_0()
            .when(self.look == PickerLook::Segment, |root| {
                root.flex_shrink_1().max_w(px(SEGMENT_MAX))
            })
            .when(self.look == PickerLook::Heading, |root| {
                root.flex_shrink_1().h(px(32.)).max_w(px(360.))
            })
            .items_center()
            .child(trigger)
            .children(popover)
            .children(plain)
            .children(self.lifted_row(&theme, cx))
            .children(self.drag_listeners(cx))
            .child(self.project_menu.clone())
    }
}

#[cfg(test)]
#[path = "project_picker/keyboard_tests.rs"]
mod keyboard_tests;

#[cfg(test)]
mod tests;
