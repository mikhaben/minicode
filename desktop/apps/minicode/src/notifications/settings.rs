use std::collections::HashMap;

use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, FocusHandle, FontWeight, Global,
    IntoElement, ParentElement, Render, Role, ScrollAnchor, ScrollHandle, SharedString, Styled,
    Subscription, Toggled, Window, div, prelude::*, px, relative,
};
use minicode_app_client::rules::collation::locale_compare;
use minicode_app_client::rules::notification_prefs::{CATEGORIES, is_muted};
use minicode_app_client::rules::paths::path_key;
use minicode_connection::minicode_protocol::settings::{
    NotificationCategory, NotificationSource, NotificationSourceKind,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::button::Button;
use minicode_ui::controls::{Toggle, ToggleLook};
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::theme::theme;

use super::mute::MuteControl;
use super::prefs::{ProjectNotifications, now};
use crate::project_appearance::{MarkPlace, project_mark};
use minicode_app_client::rules::appearance::resolve_project_appearance;
use minicode_ui::type_scale::{PX_12, PX_13, TextStep, TypeScaled};

pub const TITLE: &str = "Project notifications";
pub const DESCRIPTION: &str = "Choose sounds, banners and sidebar indicators by category. Mute pauses them without changing your choices. Unread items stay marked in Inbox.";
pub const EMPTY: &str =
    "Open a project or connect an Inbox provider to configure its notifications.";
pub const SELECT: &str = "Select projects";
pub const DONE: &str = "Done";
pub const SELECT_ALL: &str = "Select all projects";
pub const MUTED_HINT: &str =
    "Your category choices apply when notifications resume. You can edit them while muted.";
pub const PAUSED: &str = "All notifications paused";
pub const ALL_ENABLED: &str = "All categories enabled";
pub const LOCAL_ORIGIN: &str = "Local project";
pub const REMOTE_ORIGIN: &str = "Remote project";
const REMOTE_PREFIX: &str = "remote://";
const TITLE_TEXT: TextStep = PX_13;
const TEXT: TextStep = PX_12;
const HEADER_GAP: f32 = 16.;
const HEADER_PB: f32 = 10.;
const HEADER_MIN: f32 = 240.;
const DESCRIPTION_MT: f32 = 4.;
const ROW_PAD_X: f32 = 16.;
const ROW_PAD_Y: f32 = 14.;
const ROW_GAP_X: f32 = 24.;
const ROW_GAP_Y: f32 = 12.;
const IDENTITY_GAP: f32 = 12.;
const IDENTITY_MIN: f32 = 200.;
const BAR_MIN: f32 = 36.;
const BAR_GAP: f32 = 12.;
const BAR_LABEL_GAP: f32 = 10.;
const MARK: f32 = 16.;
const CHEVRON: f32 = 14.;
const PANEL_INSET: f32 = 28.;
const PANEL_INSET_SELECTING: f32 = 56.;
const CATEGORY_MIN: f32 = 44.;
const CATEGORY_GAP: f32 = 24.;
const CHECKBOX: f32 = 16.;
const CHECK_ICON: f32 = 12.;
const HIGHLIGHT_ALPHA: f32 = 0.6;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub path: String,
    pub request: u64,
}

impl Global for Target {}

pub fn request_target(path: &str, cx: &mut App) {
    let request = cx.try_global::<Target>().map_or(0, |target| target.request) + 1;
    cx.set_global(Target {
        path: path.to_owned(),
        request,
    });
}

pub struct ProjectNotificationSettings {
    store: Entity<ProjectNotifications>,
    paths: Vec<String>,
    names: HashMap<String, String>,
    looks: HashMap<String, crate::sessions::ProjectLook>,
    scroll: ScrollHandle,
    cards: HashMap<String, (FocusHandle, ScrollAnchor)>,
    target_pending: bool,
    target: Option<String>,
    followed: u64,
    highlighted: bool,
    selecting: bool,
    selected: Vec<String>,
    expanded: Option<String>,
    controls: HashMap<String, Entity<MuteControl>>,
    selection: Entity<MuteControl>,
    _store: Subscription,
    _target: Subscription,
}

fn categories(project: &NotificationSource) -> Vec<(NotificationCategory, &'static str)> {
    CATEGORIES
        .into_iter()
        .filter(|(category, _)| {
            project.kind != NotificationSourceKind::Local
                || !matches!(
                    category,
                    NotificationCategory::PullRequests | NotificationCategory::Issues
                )
        })
        .collect()
}

fn origin(project: &NotificationSource, names: &HashMap<String, String>) -> String {
    project
        .paths
        .iter()
        .find_map(|path| {
            path.strip_prefix(REMOTE_PREFIX)?
                .split_once('/')
                .map(|(env, _)| env)
        })
        .map_or_else(
            || LOCAL_ORIGIN.to_owned(),
            |env| {
                names
                    .get(env)
                    .cloned()
                    .unwrap_or_else(|| REMOTE_ORIGIN.to_owned())
            },
        )
}

pub fn summary(
    project: &NotificationSource,
    store: &ProjectNotifications,
    at: u64,
    names: &HashMap<String, String>,
) -> String {
    let muted = store
        .preference(&project.id)
        .is_some_and(|preference| is_muted(preference, at));
    let categories = categories(project);
    let disabled = store
        .preference(&project.id)
        .map(|preference| preference.disabled.as_slice())
        .unwrap_or_default();
    let enabled = categories
        .iter()
        .filter(|(category, _)| !disabled.contains(category))
        .count();
    let state = if muted {
        PAUSED.to_owned()
    } else if enabled == categories.len() {
        ALL_ENABLED.to_owned()
    } else {
        format!("{enabled} of {} enabled", categories.len())
    };
    match project.kind {
        NotificationSourceKind::Local => format!("{} · {state}", origin(project, names)),
        NotificationSourceKind::Repository | NotificationSourceKind::Unknown => state,
    }
}

impl ProjectNotificationSettings {
    pub fn new(store: Entity<ProjectNotifications>, cx: &mut Context<Self>) -> Self {
        let observed = cx.observe(&store, |_, _, cx| cx.notify());
        let selection = cx.new(|cx| MuteControl::new(store.clone(), Vec::new(), cx));
        let targeted = cx.observe_global::<Target>(|page: &mut Self, cx| page.follow_target(cx));
        let mut page = Self {
            store,
            paths: Vec::new(),
            names: HashMap::new(),
            looks: HashMap::new(),
            scroll: ScrollHandle::new(),
            cards: HashMap::new(),
            target_pending: false,
            target: None,
            followed: 0,
            highlighted: false,
            selecting: false,
            selected: Vec::new(),
            expanded: None,
            controls: HashMap::new(),
            selection,
            _store: observed,
            _target: targeted,
        };
        page.follow_target(cx);
        page
    }

    pub fn set_paths(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        self.paths = paths;
        cx.notify();
    }

    pub(crate) fn set_names(&mut self, names: HashMap<String, String>, cx: &mut Context<Self>) {
        if self.names == names {
            return;
        }
        self.names = names;
        cx.notify();
    }

    pub(crate) fn set_scroll(&mut self, scroll: ScrollHandle) {
        self.scroll = scroll;
    }

    pub(crate) fn set_looks(
        &mut self,
        looks: HashMap<String, crate::sessions::ProjectLook>,
        cx: &mut Context<Self>,
    ) {
        self.looks = looks;
        cx.notify();
    }

    fn appearance(&self, path: &str) -> minicode_app_client::rules::appearance::ProjectAppearance {
        let look = self.looks.get(path).cloned().unwrap_or_default();
        resolve_project_appearance(path, look.fields())
    }

    fn follow_target(&mut self, cx: &mut Context<Self>) {
        let Some(target) = cx.try_global::<Target>().cloned() else {
            return;
        };
        if target.request == self.followed {
            return;
        }
        self.followed = target.request;
        self.target = Some(target.path);
        self.expanded = self.target_id(cx);
        self.target_pending = true;
        cx.notify();
    }

    pub fn set_highlighted(&mut self, highlighted: bool, cx: &mut Context<Self>) {
        if self.highlighted != highlighted {
            self.highlighted = highlighted;
            cx.notify();
        }
    }

    pub fn projects(&self, cx: &App) -> Vec<NotificationSource> {
        let paths: Vec<String> = self.paths.iter().chain(&self.target).cloned().collect();
        let mut projects = self.store.read(cx).selection(&paths);
        projects.sort_by(|a, b| locale_compare(&a.name, &b.name));
        projects
    }

    pub fn expanded(&self) -> Option<&str> {
        self.expanded.as_deref()
    }

    fn target_id(&self, cx: &App) -> Option<String> {
        let target = path_key(self.target.as_deref()?);
        self.projects(cx)
            .into_iter()
            .find(|project| project.paths.iter().any(|path| path_key(path) == target))
            .map(|project| project.id)
    }

    fn selected_ids(&self, projects: &[NotificationSource]) -> Vec<String> {
        self.selected
            .iter()
            .filter(|id| projects.iter().any(|project| &project.id == *id))
            .cloned()
            .collect()
    }

    fn toggle_selecting(&mut self, cx: &mut Context<Self>) {
        self.selecting = !self.selecting;
        self.selected.clear();
        self.sync_selection(cx);
    }

    fn select(&mut self, id: String, on: bool, cx: &mut Context<Self>) {
        self.selected.retain(|selected| *selected != id);
        if on {
            self.selected.push(id);
        }
        self.sync_selection(cx);
    }

    fn select_all(&mut self, on: bool, cx: &mut Context<Self>) {
        self.selected = if on {
            self.projects(cx)
                .into_iter()
                .map(|project| project.id)
                .collect()
        } else {
            Vec::new()
        };
        self.sync_selection(cx);
    }

    fn sync_selection(&mut self, cx: &mut Context<Self>) {
        let ids = self.selected_ids(&self.projects(cx));
        self.selection
            .update(cx, |control, cx| control.set_projects(ids, cx));
        cx.notify();
    }

    fn control(&mut self, id: &str, cx: &mut Context<Self>) -> Entity<MuteControl> {
        if let Some(control) = self.controls.get(id) {
            return control.clone();
        }
        let store = self.store.clone();
        let ids = vec![id.to_owned()];
        let control = cx.new(|cx| MuteControl::new(store, ids, cx));
        self.controls.insert(id.to_owned(), control.clone());
        control
    }

    fn header(
        &self,
        has_projects: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        div()
            .flex()
            .flex_wrap()
            .items_end()
            .gap(px(HEADER_GAP))
            .pb(px(HEADER_PB))
            .child(
                div()
                    .flex_1()
                    .min_w(px(HEADER_MIN))
                    .child(
                        div()
                            .text_step(TITLE_TEXT)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(TITLE),
                    )
                    .child(
                        div()
                            .mt(px(DESCRIPTION_MT))
                            .text_step(TEXT)
                            .line_height(relative(1.625))
                            .text_color(theme.text_tertiary)
                            .child(DESCRIPTION),
                    ),
            )
            .when(has_projects, |header| {
                header.child(
                    div().flex_none().pb(px(2.)).child(
                        Button::secondary(
                            "project-notifications-select",
                            if self.selecting { DONE } else { SELECT },
                        )
                        .on_click(
                            cx.listener(|page, _: &ClickEvent, _, cx| page.toggle_selecting(cx)),
                        ),
                    ),
                )
            })
    }

    fn selection_bar(
        &self,
        projects: &[NotificationSource],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let selected = self.selected_ids(projects).len();
        let all = selected == projects.len();
        let mixed = selected > 0 && !all;
        let label = if selected > 0 {
            format!("{selected} selected")
        } else {
            SELECT_ALL.to_owned()
        };
        div()
            .flex()
            .flex_wrap()
            .min_h(px(BAR_MIN))
            .px(px(ROW_PAD_X))
            .py(px(ROW_PAD_Y))
            .items_center()
            .justify_between()
            .gap(px(BAR_GAP))
            .border_b_1()
            .border_color(theme.stroke_separator)
            .child(
                div()
                    .id("project-notifications-select-all")
                    .named(Role::CheckBox, SELECT_ALL)
                    .aria_toggled(if mixed {
                        Toggled::Mixed
                    } else if all {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .reachable(minicode_outline(theme))
                    .flex()
                    .items_center()
                    .gap(px(BAR_LABEL_GAP))
                    .cursor_pointer()
                    .text_step(TEXT)
                    .text_color(theme.text_tertiary)
                    .hover(|style| style.text_color(theme.text_secondary))
                    .on_click(
                        cx.listener(move |page, _: &ClickEvent, _, cx| page.select_all(!all, cx)),
                    )
                    .child(checkbox(all, mixed, theme))
                    .child(label),
            )
            .when(selected > 0, |bar| bar.child(self.selection.clone()))
    }

    fn project(
        &mut self,
        project: &NotificationSource,
        last: bool,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = project.id.clone();
        let (focus, anchor) = self
            .cards
            .entry(id.clone())
            .or_insert_with(|| {
                (
                    cx.focus_handle(),
                    ScrollAnchor::for_handle(self.scroll.clone()),
                )
            })
            .clone();
        if self.target_pending && self.target_id(cx).as_deref() == Some(id.as_str()) {
            let focus = focus.clone();
            let anchor = anchor.clone();
            self.target_pending = false;
            window.on_next_frame(move |window, cx| {
                focus.focus(window, cx);
                anchor.scroll_to(window, cx);
            });
        }
        let store = self.store.read(cx);
        let at = now();
        let muted = store
            .preference(&id)
            .is_some_and(|preference| is_muted(preference, at));
        let summary = summary(project, store, at, &self.names);
        let disabled: Vec<NotificationCategory> = store
            .preference(&id)
            .map(|preference| preference.disabled.clone())
            .unwrap_or_default();
        let expanded = self.expanded.as_deref() == Some(id.as_str());
        let selecting = self.selecting;
        let selected = self.selected.contains(&id);
        let control = self.control(&id, cx);
        let mark_path = project.paths.first().cloned();
        let mark = div()
            .flex()
            .flex_none()
            .size(px(MARK))
            .items_center()
            .justify_center()
            .children(match mark_path {
                Some(path) => project_mark(
                    &self.appearance(&path).mark,
                    px(MARK),
                    MarkPlace::Leading,
                    cx,
                ),
                None => {
                    Some(Icon::new(HugeIcon::Folder, px(MARK), theme.text_faint).into_any_element())
                }
            });
        let toggle_id = id.clone();
        let identity_selector = format!("project-notifications-{id}");
        let identity = div()
            .id(SharedString::from(identity_selector.clone()))
            .named(
                Role::Button,
                format!("Notification categories for {}", project.name),
            )
            .aria_expanded(expanded)
            .reachable(minicode_outline(theme))
            .debug_selector(move || identity_selector.clone())
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(IDENTITY_GAP))
            .cursor_pointer()
            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                page.expanded = if page.expanded.as_deref() == Some(toggle_id.as_str()) {
                    None
                } else {
                    Some(toggle_id.clone())
                };
                cx.notify();
            }))
            .child(mark)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_step(TITLE_TEXT)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(project.name.clone()),
                    )
                    .child(
                        div()
                            .mt(px(DESCRIPTION_MT))
                            .text_step(TEXT)
                            .line_height(relative(1.625))
                            .text_color(theme.text_tertiary)
                            .child(summary),
                    ),
            )
            .child(Icon::new(
                if expanded {
                    HugeIcon::ChevronDown
                } else {
                    HugeIcon::ChevronRight
                },
                px(CHEVRON),
                theme.text_faint,
            ));
        let select_id = id.clone();
        let row = div()
            .flex()
            .flex_wrap()
            .px(px(ROW_PAD_X))
            .py(px(ROW_PAD_Y))
            .items_center()
            .justify_between()
            .gap_x(px(ROW_GAP_X))
            .gap_y(px(ROW_GAP_Y))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w(px(IDENTITY_MIN))
                    .items_center()
                    .gap(px(IDENTITY_GAP))
                    .when(selecting, |left| {
                        left.child(
                            div()
                                .id(SharedString::from(format!(
                                    "project-notifications-pick-{id}"
                                )))
                                .named(Role::CheckBox, format!("Select {}", project.name))
                                .aria_toggled(if selected {
                                    Toggled::True
                                } else {
                                    Toggled::False
                                })
                                .reachable(minicode_outline(theme))
                                .cursor_pointer()
                                .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                    page.select(select_id.clone(), !selected, cx)
                                }))
                                .child(checkbox(selected, false, theme)),
                        )
                    })
                    .child(identity),
            )
            .child(div().ml_auto().max_w_full().child(control));
        let panel =
            expanded.then(|| {
                let count = categories(project).len();
                div()
                    .border_t_1()
                    .border_color(theme.stroke_separator)
                    .px(px(ROW_PAD_X))
                    .child(
                        div()
                            .pl(px(if selecting {
                                PANEL_INSET_SELECTING
                            } else {
                                PANEL_INSET
                            }))
                            .when(muted, |panel| {
                                panel.child(
                                    div()
                                        .pt(px(ROW_PAD_Y))
                                        .text_step(TEXT)
                                        .line_height(relative(1.625))
                                        .text_color(theme.text_tertiary)
                                        .child(MUTED_HINT),
                                )
                            })
                            .children(categories(project).into_iter().enumerate().map(
                                |(index, (category, label))| {
                                    let on = !disabled.contains(&category);
                                    let store = self.store.downgrade();
                                    let project_id = id.clone();
                                    let row_store = store.clone();
                                    let row_id = id.clone();
                                    div()
                                        .id(SharedString::from(format!(
                                            "category-row-{id}-{category:?}"
                                        )))
                                        .cursor_pointer()
                                        .on_click(move |_, _, cx| {
                                            let _ = row_store.update(cx, |store, cx| {
                                                store.set_category(&row_id, category, !on, cx)
                                            });
                                        })
                                        .flex()
                                        .min_h(px(CATEGORY_MIN))
                                        .py(px(ROW_PAD_Y))
                                        .items_center()
                                        .justify_between()
                                        .gap(px(CATEGORY_GAP))
                                        .when(index + 1 < count, |row| {
                                            row.border_b_1().border_color(theme.stroke_separator)
                                        })
                                        .text_step(TITLE_TEXT)
                                        .text_color(theme.text)
                                        .child(label)
                                        .child(
                                            Toggle::new(
                                                SharedString::from(format!(
                                                    "project-notifications-{id}-{category:?}"
                                                )),
                                                format!("{label} for {}", project.name),
                                                on,
                                                ToggleLook::minicode(theme),
                                            )
                                            .on_change(move |on, _, cx| {
                                                cx.stop_propagation();
                                                let _ = store.update(cx, |store, cx| {
                                                    store.set_category(
                                                        &project_id,
                                                        category,
                                                        on,
                                                        cx,
                                                    )
                                                });
                                            }),
                                        )
                                },
                            )),
                    )
            });
        div()
            .id(SharedString::from(format!("notification-card-{id}")))
            .named(Role::Group, project.name.clone())
            .track_focus(&focus)
            .anchor_scroll(Some(anchor))
            .when(!last, |card| {
                card.border_b_1().border_color(theme.stroke_separator)
            })
            .child(row)
            .children(panel)
            .into_any_element()
    }
}

fn checkbox(checked: bool, mixed: bool, theme: &Theme) -> impl IntoElement + use<> {
    let filled = checked || mixed;
    div()
        .flex()
        .flex_none()
        .size(px(CHECKBOX))
        .items_center()
        .justify_center()
        .rounded(RADIUS_DESKTOP.xs)
        .border_1()
        .border_color(if filled {
            theme.accent
        } else {
            theme.stroke_strong
        })
        .when(filled, |box_| box_.bg(theme.accent))
        .when(filled, |box_| {
            box_.child(Icon::new(
                if mixed {
                    HugeIcon::Minus
                } else {
                    HugeIcon::Check
                },
                px(CHECK_ICON),
                theme.on_accent,
            ))
        })
}

impl Render for ProjectNotificationSettings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let projects = self.projects(cx);
        if self.target_pending
            && let Some(id) = self.target_id(cx)
        {
            self.expanded = Some(id);
        }
        self.cards
            .retain(|id, _| projects.iter().any(|project| &project.id == id));
        self.controls
            .retain(|id, _| projects.iter().any(|project| &project.id == id));
        let count = projects.len();
        let rows: Vec<AnyElement> = projects
            .iter()
            .enumerate()
            .map(|(index, project)| self.project(project, index + 1 == count, &theme, window, cx))
            .collect();
        let border = if self.highlighted {
            theme.accent.opacity(HIGHLIGHT_ALPHA)
        } else {
            theme.stroke_control
        };
        div()
            .debug_selector(|| "settings-project-notifications".to_owned())
            .id("project-notifications")
            .on_key_down(minicode_ui::focus::traverse)
            .relative()
            .children(minicode_ui::locator::surface(
                cx,
                "project-notifications",
                TITLE,
            ))
            .child(self.header(count > 0, &theme, cx))
            .child(
                div()
                    .overflow_hidden()
                    .rounded(RADIUS_DESKTOP.lg)
                    .border_1()
                    .border_color(border)
                    .bg(theme.fill_subtle)
                    .when(count == 0, |card| {
                        card.child(
                            div()
                                .px(px(ROW_PAD_X))
                                .py(px(ROW_PAD_Y))
                                .text_step(TEXT)
                                .line_height(relative(1.625))
                                .text_color(theme.text_tertiary)
                                .child(EMPTY),
                        )
                    })
                    .when(count > 0 && self.selecting, |card| {
                        card.child(self.selection_bar(&projects, &theme, cx))
                    })
                    .children(rows),
            )
    }
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
