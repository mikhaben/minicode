use super::*;
use gpui::{App, RenderOnce, WeakEntity};
use minicode_ui::focus::{ButtonFocus, TracksButton};
use minicode_ui::popover::Dismiss;
use minicode_ui::type_scale::{LEADING_TIGHT, SM, TypeScaled};

struct State {
    open: bool,
    keyboard: bool,
    anchor: AnchorSlot,
    focus: ButtonFocus,
}

#[derive(IntoElement)]
pub(super) struct ProjectlessPicker {
    workspace: WeakEntity<Workspace>,
    projects: Vec<PickerProject>,
    terminal: bool,
}

impl Workspace {
    pub(super) fn projectless_picker(&self, cx: &mut Context<Self>) -> Option<ProjectlessPicker> {
        let cwd = self
            .new_session_draft()
            .map(|draft| draft.read(cx).cwd().to_owned())
            .or_else(|| self.new_session_project(cx));
        if self.layout.rail_open
            || cwd
                .as_deref()
                .is_some_and(minicode_display::paths::looks_like_project)
        {
            return None;
        }
        Some(ProjectlessPicker {
            workspace: cx.weak_entity(),
            projects: self
                .sessions
                .projects()
                .iter()
                .filter(|project| project.listed)
                .map(|project| {
                    PickerProject::of_host(&HostProject {
                        cwd: project.cwd.clone(),
                        label: project.look.label.clone(),
                        ..HostProject::default()
                    })
                })
                .collect(),
            terminal: self.machine.as_ref().is_some_and(|machine| {
                matches!(machine.status(cx), Some(MachineStatus::Open { .. }))
            }),
        })
    }
}

impl RenderOnce for ProjectlessPicker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state("projectless-picker-state", cx, |_, cx| State {
            open: false,
            keyboard: false,
            anchor: AnchorSlot::default(),
            focus: ButtonFocus::new(cx),
        });
        let (open, anchor, focus, keyboard) = {
            let state = state.read(cx);
            (
                state.open,
                state.anchor.clone(),
                state.focus.clone(),
                state.keyboard,
            )
        };
        let click = state.clone();
        let keyed = state.clone();
        let theme = *theme(cx);
        let trigger = div()
            .id("projectless-picker")
            .debug_selector(|| "projectless-picker".into())
            .named(Role::Button, "Project ~")
            .relative()
            .children(minicode_ui::locator::locator(
                cx,
                minicode_ui::locator::Target::Press,
                Some("projectless-picker".into()),
                "Project ~".into(),
            ))
            .aria_expanded(open)
            .track_button(&focus)
            .focus_visible(move |style| style.outline(px(2.), px(0.), theme.accent))
            .flex()
            .items_center()
            .h_full()
            .px(px(24.))
            .text_step(SM.with_leading(LEADING_TIGHT))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text_tertiary)
            .cursor_pointer()
            .hover(move |style| style.bg(theme.fill_subtle))
            .when(open, |style| style.bg(theme.fill_selected))
            .child(anchor.probe())
            .child("No project")
            .on_click(move |event, window, cx| {
                click.update(cx, |state, _| {
                    state.open = !state.open;
                    state.keyboard = matches!(event, gpui::ClickEvent::Keyboard(_));
                });
                window.refresh();
            })
            .on_key_down(move |event, window, cx| {
                if event.keystroke.key == "down" {
                    keyed.update(cx, |state, _| {
                        state.open = true;
                        state.keyboard = true;
                    });
                    window.refresh();
                    cx.stop_propagation();
                }
            });
        let menu = open.then(|| {
            let items = self
                .projects
                .into_iter()
                .map(|project| {
                    let workspace = self.workspace.clone();
                    let state = state.clone();
                    let parent = minicode_app_client::rules::paths::pretty_parent(&project.path);
                    MenuItem::new(project.label, move |window, cx| {
                        state.update(cx, |state, _| state.open = false);
                        let _ = workspace.update(cx, |workspace, cx| {
                            workspace.select_project(&project.path, window, cx)
                        });
                    })
                    .icon(minicode_ui::HugeIcon::Folder)
                    .hint(parent)
                })
                .collect::<Vec<_>>();
            let mut entries = Vec::new();
            if !items.is_empty() {
                entries.push(MenuEntry::Heading("Recent projects".into()));
            }
            entries.extend(items.iter().take(5).cloned().map(MenuEntry::from));
            if items.len() > 5 {
                entries.push(
                    MenuItem::submenu("More projects", items.into_iter().skip(5))
                        .icon(minicode_ui::HugeIcon::MoreHorizontal)
                        .into(),
                );
            }
            entries.push(MenuEntry::Separator);
            let workspace = self.workspace;
            let terminal = state.clone();
            entries.push(
                MenuItem::new("New terminal", move |window, cx| {
                    terminal.update(cx, |state, _| state.open = false);
                    let _ = workspace.update(cx, |workspace, cx| {
                        workspace.open_terminal(None, window, cx)
                    });
                })
                .icon(minicode_ui::HugeIcon::Terminal)
                .disabled(!self.terminal)
                .into(),
            );
            ActionMenu::new(
                "projectless-menu",
                Anchor::Slot(anchor),
                "Project picker",
                move |reason, window, cx| {
                    state.update(cx, |state, cx| {
                        state.open = false;
                        if reason == Dismiss::Escape {
                            state.focus.focus(window, cx);
                        }
                    });
                    window.refresh();
                },
            )
            .width(px(288.))
            .max_height(px(360.))
            .submenu_max_height(px(320.))
            .align(Align::Start)
            .when(keyboard, |menu| menu.opened_by_keyboard())
            .entries(entries)
        });
        div()
            .relative()
            .flex()
            .h_full()
            .child(trigger)
            .children(menu)
    }
}
