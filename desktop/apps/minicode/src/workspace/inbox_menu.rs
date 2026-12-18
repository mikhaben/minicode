use gpui::{
    AppContext, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, Pixels, Point, Stateful, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::inbox::SeenEntry;
use minicode_app_client::rules::linked_activity::SelfActivity;
use minicode_app_client::rules::notification_prefs::{MuteChange, allows_indicator};
use minicode_app_client::rules::notification_projects::{inbox_category, inbox_item_project};
use minicode_app_client::rules::workspace_tabs::same_project_path;
use minicode_connection::minicode_protocol::automations::AutomationIssueKind;
use minicode_connection::minicode_protocol::inbox::InboxItem;
use minicode_theme::Theme;
use minicode_ui::a11y::Named;
use minicode_ui::menu::{ActionMenu, MenuEntry, MenuItem};
use minicode_ui::popover::{Align, Anchor, Popover, PopoverOptions};
use minicode_ui::theme::theme;

use super::Workspace;
use super::project_rail::rail_projects;
use crate::inbox::state::InboxState;
use crate::notifications::mute::{CUSTOM_WIDTH, FormEvent, MuteDateForm, MutePick, mute_entries};
use crate::notifications::prefs::{self, now};
use minicode_ui::type_scale::{PX_12, TypeScaled};

pub const MARK_ALL_READ: &str = "Mark all as read";
pub const NOTIFICATION_SETTINGS: &str = "Notification settings…";
pub const MUTE_ALL: &str = "Mute all projects";
pub const RESUME_MUTED: &str = "Resume muted projects";
const MENU_WIDTH: f32 = 272.;
pub const AUTOMATION_FAILED_DOT: &str = "An automation failed";
pub const AUTOMATION_LOST_DOT: &str = "An automation lost its session";

#[derive(Default)]
pub struct InboxMenu {
    at: Option<Point<Pixels>>,
    error: Option<String>,
    custom: Option<(Entity<MuteDateForm>, Subscription)>,
}

pub fn projects_line(projects: usize, muted: usize) -> String {
    let noun = if projects == 1 { "project" } else { "projects" };
    format!("{projects} {noun} · {muted} muted")
}

pub(crate) fn rail_dot(
    row: Stateful<Div>,
    dot: Option<(gpui::Hsla, Option<&'static str>)>,
    selector: &'static str,
    compact: bool,
) -> Stateful<Div> {
    row.relative().when_some(dot, |row, (colour, label)| {
        let dot = div()
            .id(selector)
            .debug_selector(move || selector.into())
            .flex_none()
            .rounded_full()
            .bg(colour)
            .when_some(label, |dot, label| dot.named(gpui::Role::Image, label));
        row.child(if compact {
            dot.absolute().top(px(6.)).right(px(6.)).size(px(6.))
        } else {
            dot.size(px(8.))
        })
    })
}

pub fn automations_row(
    row: Stateful<Div>,
    dot: Option<AutomationIssueKind>,
    compact: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let dot = dot.map(|kind| match kind {
        AutomationIssueKind::LostTarget => (theme.needs, Some(AUTOMATION_LOST_DOT)),
        AutomationIssueKind::Failure | AutomationIssueKind::Unknown => {
            (theme.failed, Some(AUTOMATION_FAILED_DOT))
        }
    });
    rail_dot(row, dot, "rail-automations-dot", compact)
}

pub fn inbox_row(
    row: Stateful<Div>,
    unseen: bool,
    compact: bool,
    theme: &Theme,
    cx: &mut Context<Workspace>,
) -> Stateful<Div> {
    rail_dot(
        row,
        unseen.then_some((theme.text, None)),
        "rail-inbox-dot",
        compact,
    )
    .on_mouse_down(
        MouseButton::Right,
        cx.listener(|workspace, event: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            workspace.open_inbox_menu(event.position, cx);
        }),
    )
}

impl InboxState {
    pub fn unseen(&self, projects: &[String]) -> Vec<SeenEntry> {
        self.snapshot()
            .items
            .iter()
            .filter(|entry| entry.unseen)
            .filter(|entry| {
                entry.item.project_path.is_empty()
                    || projects
                        .iter()
                        .any(|path| same_project_path(path, &entry.item.project_path))
            })
            .map(|entry| SeenEntry::of(&entry.item))
            .collect()
    }
}

pub fn indicated(item: &InboxItem, cx: &gpui::App) -> bool {
    prefs::of(cx).is_none_or(|store| {
        allows_indicator(
            store.read(cx).preferences(),
            &inbox_item_project(item).id,
            inbox_category(item.kind),
            now(),
        )
    })
}

impl Workspace {
    pub(super) fn ensure_inbox_state(&mut self, cx: &mut Context<Self>) {
        if self.inbox_state.is_some() {
            return;
        }
        let Some(machine) = self.machine_of(None) else {
            return;
        };
        let state = cx.new(|cx| InboxState::new(machine, cx));
        self.inbox_observer = Some(cx.observe(&state, |workspace, state, cx| {
            workspace.sync_linked_updates(cx);
            remember_inbox_projects(&state, cx);
            cx.notify();
        }));
        self.inbox_state = Some(state);
    }

    pub(super) fn record_pr_activity(&mut self, number: u64, cwd: &str, cx: &mut Context<Self>) {
        self.ensure_inbox_state(cx);
        if let Some(state) = &self.inbox_state {
            let activity = SelfActivity::pr(number, cwd, crate::usage_limit::unix_ms());
            state.update(cx, |state, _| state.record(activity));
        }
    }

    pub fn inbox_unseen(&self, cx: &gpui::App) -> bool {
        self.inbox_state.as_ref().is_some_and(|state| {
            state
                .read(cx)
                .snapshot()
                .items
                .iter()
                .any(|entry| entry.unseen && indicated(&entry.item, cx))
        })
    }

    pub fn linked_update_shown(&self, session_id: &str, cx: &gpui::App) -> bool {
        self.linked_update(session_id)
            .is_some_and(|update| indicated(&update.item, cx))
    }

    pub fn inbox_projects(&self) -> Vec<String> {
        let paths: Vec<String> = self
            .sessions
            .projects()
            .iter()
            .filter(|project| project.listed && project.env.is_none())
            .map(|project| project.cwd.clone())
            .collect();
        rail_projects(&paths)
    }

    pub(super) fn inbox_project_ids(&self, cx: &gpui::App) -> (Vec<String>, Vec<String>) {
        let Some(store) = prefs::of(cx) else {
            return (Vec::new(), Vec::new());
        };
        let store = store.read(cx);
        let all: Vec<String> = store
            .selection(&self.inbox_projects())
            .into_iter()
            .map(|project| project.id)
            .collect();
        let muted = all
            .iter()
            .filter(|id| store.is_muted(id))
            .cloned()
            .collect();
        (all, muted)
    }

    pub fn inbox_menu_open(&self) -> bool {
        self.inbox_menu.at.is_some()
    }

    pub fn open_inbox_menu(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.inbox_menu = InboxMenu {
            at: Some(at),
            ..InboxMenu::default()
        };
        cx.notify();
    }

    pub fn inbox_mute_custom_open(&self) -> bool {
        self.inbox_menu.custom.is_some()
    }

    fn choose_inbox_mute_date(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(store) = prefs::of(cx) else {
            return;
        };
        let (all, _) = self.inbox_project_ids(cx);
        let form = cx.new(|cx| MuteDateForm::new(store, all, cx));
        let grid = form.read(cx).grid(cx);
        grid.focus(window, cx);
        let done = cx.subscribe(&form, |workspace, _, event: &FormEvent, cx| match event {
            FormEvent::Done => workspace.close_inbox_menu(cx),
            FormEvent::Cancel => {
                workspace.inbox_menu.custom = None;
                cx.notify();
            }
        });
        self.inbox_menu.custom = Some((form, done));
        cx.notify();
    }

    fn resume_inbox_projects(&mut self, cx: &mut Context<Self>) {
        let (_, muted) = self.inbox_project_ids(cx);
        if let Some(store) = prefs::of(cx)
            && !muted.is_empty()
        {
            store.update(cx, |store, cx| store.mute(&muted, MuteChange::Resume, cx));
        }
        self.close_inbox_menu(cx);
    }

    fn close_inbox_menu(&mut self, cx: &mut Context<Self>) {
        self.inbox_menu = InboxMenu::default();
        cx.notify();
    }

    pub fn mark_inbox_read(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.inbox_state.clone() else {
            return;
        };
        let entries = state.read(cx).unseen(&self.inbox_projects());
        if entries.is_empty() {
            return;
        }
        let marked = state.update(cx, |state, cx| state.mark_read(entries, cx));
        cx.spawn(async move |workspace, cx| {
            let (_, error) = marked.await;
            let _ = workspace.update(cx, |workspace, cx| match error {
                Some(error) => {
                    workspace.inbox_menu.error = Some(error);
                    cx.notify();
                }
                None => workspace.close_inbox_menu(cx),
            });
        })
        .detach();
    }

    pub(super) fn inbox_mute_popover(&self, cx: &mut Context<Self>) -> Option<Popover> {
        let at = self.inbox_menu.at?;
        let (form, _) = self.inbox_menu.custom.as_ref()?;
        let theme = *theme(cx);
        let workspace = cx.entity().downgrade();
        Some(
            minicode_ui::menu::picker::picker_popover("inbox-mute-custom", Anchor::Point(at))
                .options(PopoverOptions {
                    align: Align::Start,
                    gap: px(0.),
                    width: Some(px(CUSTOM_WIDTH)),
                    ..PopoverOptions::default()
                })
                .on_dismiss(move |_, _, cx| {
                    let _ = workspace.update(cx, |workspace, cx| workspace.close_inbox_menu(cx));
                })
                .child(
                    minicode_ui::menu::picker::picker_card()
                        .id("inbox-mute-custom")
                        .debug_selector(|| "inbox-mute-custom".into())
                        .overflow_y_scroll()
                        .child(
                            div()
                                .text_step(PX_12)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_secondary)
                                .child(MUTE_ALL),
                        )
                        .child(form.clone()),
                ),
        )
    }

    pub(super) fn inbox_menu(&self, cx: &mut Context<Self>) -> Option<ActionMenu> {
        let at = self.inbox_menu.at?;
        if self.inbox_menu.custom.is_some() {
            return None;
        }
        let theme = *theme(cx);
        let projects = self.inbox_projects();
        let unseen = self
            .inbox_state
            .as_ref()
            .is_some_and(|state| !state.read(cx).unseen(&projects).is_empty());
        let (all, muted) = self.inbox_project_ids(cx);
        let workspace = cx.entity().downgrade();
        let mute = {
            let workspace = workspace.clone();
            let entries = prefs::of(cx)
                .map(|store| {
                    mute_entries(
                        &store,
                        &all,
                        move |pick, window, cx| {
                            let _ = workspace.update(cx, |workspace, cx| match pick {
                                MutePick::Applied => workspace.close_inbox_menu(cx),
                                MutePick::Custom => workspace.choose_inbox_mute_date(window, cx),
                            });
                        },
                        cx,
                    )
                })
                .unwrap_or_default();
            MenuItem::submenu(MUTE_ALL, entries)
                .icon(minicode_ui::HugeIcon::BellOff)
                .disabled(all.is_empty())
        };
        let resume = {
            let workspace = workspace.clone();
            MenuItem::new(RESUME_MUTED, move |_, cx| {
                let _ = workspace.update(cx, |workspace, cx| workspace.resume_inbox_projects(cx));
            })
            .icon(minicode_ui::LucideIcon::Bell)
            .disabled(muted.is_empty())
        };
        let read = {
            let workspace = workspace.clone();
            MenuItem::new(MARK_ALL_READ, move |_, cx| {
                let _ = workspace.update(cx, |workspace, cx| workspace.mark_inbox_read(cx));
            })
            .icon(minicode_ui::HugeIcon::CheckCheck)
            .disabled(!unseen)
        };
        let settings = {
            let workspace = workspace.clone();
            MenuItem::new(NOTIFICATION_SETTINGS, move |window, cx| {
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.close_inbox_menu(cx);
                    workspace.open_inbox_settings(window, cx);
                });
            })
            .icon(minicode_ui::HugeIcon::Settings)
        };
        let header = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .px(px(8.))
            .py(px(6.))
            .text_step(PX_12)
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child("Inbox"),
            )
            .child(
                div()
                    .debug_selector(|| "inbox-menu-projects".into())
                    .text_color(theme.text_tertiary)
                    .child(projects_line(all.len(), muted.len())),
            )
            .children(
                self.inbox_menu
                    .error
                    .clone()
                    .map(|error| div().text_color(theme.failed).child(error)),
            );
        Some(
            ActionMenu::new(
                "inbox-menu",
                Anchor::Point(at),
                "Inbox actions",
                move |_, _: &mut Window, cx| {
                    let _ = workspace.update(cx, |workspace, cx| workspace.close_inbox_menu(cx));
                },
            )
            .width(px(MENU_WIDTH))
            .align(Align::Start)
            .header(header.into_any_element())
            .entries([
                MenuEntry::Item(read),
                MenuEntry::Separator,
                MenuEntry::Item(mute),
                MenuEntry::Item(resume),
                MenuEntry::Item(settings),
            ]),
        )
    }
}

fn remember_inbox_projects(state: &Entity<InboxState>, cx: &mut gpui::App) {
    let Some(store) = prefs::of(cx) else {
        return;
    };
    let projects: Vec<_> = state
        .read(cx)
        .snapshot()
        .items
        .iter()
        .map(|entry| inbox_item_project(&entry.item))
        .collect();
    store.update(cx, |store, cx| store.remember(&projects, cx));
}
