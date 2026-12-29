use gpui::{
    AnyElement, Context, FontWeight, IntoElement, KeyDownEvent, MouseButton, ParentElement, Render,
    SharedString, Styled, Window, div, prelude::*, px, size, transparent_black,
};
use minicode_app_client::rules::labels::{RUNTIME_MODES, runtime_mode_hint, runtime_mode_label};
use minicode_app_client::rules::paths::{pretty_parent, project_name};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::field::{Down, Paste, Submit, Up};
use minicode_ui::harness_mark;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::keycap::{Keycap, KeycapLook};
use minicode_ui::theme::theme;
use minicode_ui::tooltip::tooltip;

use super::attachments::ADDING;
use super::panel::{MAX_HEIGHT, WIDTH};
use super::workspace::GitKind;
use super::{
    DRAFT_DESCRIPTION, Picker, QuickComposer, QuickProject, filter_quick_projects,
    quick_prompt_mode,
};
use crate::access_picker::{mode_icon, mode_ink};
use crate::project_appearance::{MarkPlace, project_mark};
use minicode_connection::minicode_protocol::sessions::WorkspaceMode;
use minicode_source_control::branch_picker::{GitTrigger, git_trigger};
use minicode_source_control::workspace_picker::{workspace_icon, workspace_label};
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::type_scale::{PX_10, PX_11, PX_12, PX_13, PX_16, TextStep, TypeScaled};

const HANDLE_HEIGHT: f32 = 12.;
const HANDLE_TOP: f32 = 4.;
const HANDLE_WIDTH: f32 = 24.;
const HANDLE_THICKNESS: f32 = 2.;
const CLOSE_RIGHT: f32 = 8.;
const CLOSE_TOP: f32 = 14.;
const CLOSE_SIZE: f32 = 20.;
const CLOSE_ICON: f32 = 12.;
const HEADER_X: f32 = 20.;
const HEADER_TOP: f32 = 12.;
const HEADER_RIGHT: f32 = 32.;
const HEADER_GAP: f32 = 8.;
const PROJECT_HEIGHT: f32 = 24.;
const PROJECT_X: f32 = 6.;
const PROJECT_GAP: f32 = 6.;
const PROJECT_MAX: f32 = 0.4;
const WORKSPACE_MAX: f32 = 192.;
const MARK: f32 = 12.;
const CHEVRON: f32 = 12.;
const CHEVRON_OPACITY: f32 = 0.6;
const PROMPT_TEXT: TextStep = PX_16;
const PROMPT_LINE: f32 = 24.;
const PROMPT_LEFT: f32 = 20.;
const PROMPT_RIGHT: f32 = 36.;
const PROMPT_TOP: f32 = 16.;
const PROMPT_BOTTOM: f32 = 8.;
const FOOTER_X: f32 = 12.;
const FOOTER_Y: f32 = 8.;
const FOOTER_GAP: f32 = 6.;
const CHIP_X: f32 = 8.;
const CHIP_Y: f32 = 4.;
const CHIP_ICON: f32 = 14.;
const SMALL: TextStep = PX_12;
const META: TextStep = PX_11;
const TEXT: TextStep = PX_13;
const HINTS_GAP: f32 = 12.;
const KEY_GAP: f32 = 4.;
const ERROR_MAX: f32 = 288.;
const START_X: f32 = 10.;
const START_Y: f32 = 4.;
const DISABLED: f32 = 0.4;
const PROJECT_DISABLED: f32 = 0.5;
const LIST_PAD: f32 = 8.;
const OPTION_X: f32 = 8.;
const OPTION_Y: f32 = 6.;
const OPTION_GAP: f32 = 10.;
const OPTION_STACK_GAP: f32 = 2.;
const COMMAND_ICON: f32 = 14.;
const COMMAND_GAP: f32 = 6.;
const MODE_X: f32 = 12.;
const MODE_Y: f32 = 8.;
const MODE_GAP: f32 = 12.;
const MODE_ICON: f32 = 16.;
const MODE_HINT_TOP: f32 = 2.;
const CHECK: f32 = 14.;
const SEARCH_X: f32 = 16.;
const SEARCH_Y: f32 = 8.;
const SEARCH_ICON: f32 = 14.;
const PROJECTS_MAX: f32 = 256.;
const PARENT_GAP: f32 = 12.;
const EMPTY_PAD: f32 = 8.;
const FIT_TOLERANCE: f32 = 0.5;
const CARD_TINT: f32 = 0.45;

fn kbd(label: &'static str, theme: &Theme) -> Keycap {
    Keycap::text(
        label,
        KeycapLook {
            radius: RADIUS_DESKTOP.xs,
            fill: transparent_black(),
            border: Some(theme.stroke_control),
            ink: theme.text_tertiary,
            text_size: PX_10,
            padding_x: px(4.),
            padding_y: px(0.),
            font: None,
        },
    )
}

fn option_row(id: SharedString, active: bool, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.clone())
        .debug_selector(move || id.to_string())
        .role(gpui::Role::ListBoxOption)
        .flex()
        .w_full()
        .rounded(RADIUS_DESKTOP.md)
        .px(px(OPTION_X))
        .py(px(OPTION_Y))
        .text_step(TEXT)
        .when(active, |row| {
            row.bg(theme.fill_selected).text_color(theme.text)
        })
        .when(!active, |row| row.text_color(theme.text_secondary))
}

impl QuickComposer {
    fn chip(
        &self,
        id: &'static str,
        picker: Picker,
        label: &'static str,
        name: impl Into<SharedString>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let open = self.picker == Some(picker);
        let locked = picker == Picker::Permissions && self.substitute;
        let hover = theme.fill_hover;
        let text = theme.text;
        div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .relative()
            .named(
                if locked {
                    gpui::Role::Status
                } else {
                    gpui::Role::Button
                },
                name,
            )
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(FOOTER_GAP))
            .rounded(RADIUS_DESKTOP.sm)
            .px(px(CHIP_X))
            .py(px(CHIP_Y))
            .text_step(SMALL)
            .when(open, |chip| {
                chip.bg(theme.fill_selected).text_color(theme.text)
            })
            .when(!open && !locked, |chip| {
                chip.text_color(theme.text_secondary)
                    .hover(move |chip| chip.bg(hover).text_color(text))
            })
            .when(locked, |chip| chip.opacity(DISABLED))
            .when(!locked, |chip| {
                chip.children(minicode_ui::locator::locator(
                    cx,
                    minicode_ui::locator::Target::Press,
                    Some(id.into()),
                    label.into(),
                ))
                .reachable(minicode_outline(theme))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(
                    cx.listener(move |quick, _, window, cx| quick.open_picker(picker, window, cx)),
                )
            })
    }

    fn workspace_controls(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = self.git_enabled();
        let workspace = self.workspace();
        let worktree_mode = workspace.mode == WorkspaceMode::Worktree;
        let open = self.git_open();
        let expanded = open == Some(GitKind::Workspace);
        let label = workspace_label(workspace.mode);
        let (hover, ink, tertiary) = (theme.fill_hover, theme.text, theme.text_tertiary);
        let mode = div()
            .id("quick-workspace")
            .debug_selector(|| "quick-workspace".to_owned())
            .named(
                gpui::Role::Button,
                SharedString::from(format!("Workspace {label}")),
            )
            .flex()
            .h(px(PROJECT_HEIGHT))
            .min_w_0()
            .max_w(px(WORKSPACE_MAX))
            .ml(px(-PROJECT_X))
            .items_center()
            .gap(px(PROJECT_GAP))
            .rounded(RADIUS_DESKTOP.sm)
            .px(px(PROJECT_X))
            .text_step(SMALL)
            .text_color(if expanded { ink } else { tertiary })
            .when(expanded, |button| button.bg(hover))
            .when(!enabled, |button| button.opacity(DISABLED))
            .when(enabled, |button| {
                button
                    .reachable(minicode_outline(theme))
                    .hover(move |button| button.bg(hover).text_color(ink))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_click(cx.listener(|quick, _, window, cx| {
                        quick.toggle_git(GitKind::Workspace, window, cx);
                    }))
            })
            .child(self.mode_anchor.probe())
            .child(Icon::new(
                workspace_icon(workspace.mode),
                px(CHIP_ICON),
                if expanded { ink } else { tertiary },
            ))
            .child(div().min_w_0().truncate().child(label));
        let base = self.base_label();
        let label = if worktree_mode {
            Some(format!("From {base}"))
        } else {
            self.branches
                .as_ref()
                .and_then(|branches| branches.current.clone())
                .or_else(|| self.branches_settled.then(|| "No repo".to_owned()))
        };
        let kind = if worktree_mode {
            GitKind::Base
        } else {
            GitKind::Branch
        };
        let title = if worktree_mode {
            format!("Create worktree from {base}")
        } else {
            "Choose branch".to_owned()
        };
        let git = git_trigger(
            GitTrigger {
                id: "quick-git-trigger",
                label: label.filter(|_| self.branches_settled),
                title: title.clone(),
                worktree: workspace.in_worktree(),
                expanded: open.is_some_and(|open| open != GitKind::Workspace),
                enabled,
                radius: RADIUS_DESKTOP.sm,
            },
            &self.git_anchor,
            theme,
        )
        .named(gpui::Role::Button, title)
        .when(enabled, |button| {
            button
                .reachable(minicode_outline(theme))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(cx.listener(move |quick, _, window, cx| {
                    quick.toggle_git(kind, window, cx);
                }))
        });
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(HEADER_GAP))
            .child(mode)
            .child(git)
    }

    fn header(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.picker == Some(Picker::Project);
        let empty = self.projects.is_empty();
        let project = self.project().cloned();
        let project_label = project.as_ref().map_or_else(
            || "No project".to_owned(),
            |project| project_name(&project.cwd).to_owned(),
        );
        let hover = theme.fill_hover;
        let text = theme.text;
        let ink = if open {
            theme.text
        } else {
            theme.text_tertiary
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(HEADER_GAP))
            .px(px(HEADER_X))
            .pt(px(HEADER_TOP))
            .pr(px(HEADER_RIGHT))
            .child(self.workspace_controls(theme, cx))
            .child(
                div()
                    .id("quick-project")
                    .debug_selector(|| "quick-project".to_owned())
                    .named(gpui::Role::Button, project_label.clone())
                    .when(!empty, |button| button.reachable(minicode_outline(theme)))
                    .tooltip(tooltip("Project (⌘P)"))
                    .ml_auto()
                    .flex()
                    .min_w_0()
                    .max_w(gpui::relative(PROJECT_MAX))
                    .flex_shrink_1()
                    .items_center()
                    .gap(px(PROJECT_GAP))
                    .rounded(RADIUS_DESKTOP.sm)
                    .px(px(PROJECT_X))
                    .h(px(PROJECT_HEIGHT))
                    .text_step(SMALL)
                    .text_color(ink)
                    .when(open, |button| button.bg(theme.fill_selected))
                    .when(empty, |button| button.opacity(PROJECT_DISABLED))
                    .when(!open && !empty, |button| {
                        button.hover(move |button| button.bg(hover).text_color(text))
                    })
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .when(!empty, |button| {
                        button.on_click(cx.listener(|quick, _, window, cx| {
                            quick.open_picker(Picker::Project, window, cx);
                        }))
                    })
                    .children(project.as_ref().and_then(|project| {
                        project_mark(&project.mark, px(MARK), MarkPlace::Leading, cx)
                    }))
                    .child(div().min_w_0().truncate().child(project_label))
                    .child(div().flex_none().opacity(CHEVRON_OPACITY).child(Icon::new(
                        HugeIcon::ChevronDown,
                        px(CHEVRON),
                        ink,
                    ))),
            )
    }

    fn footer(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.start.as_ref().map(|(start, _)| start.choice.harness);
        let model_label = self.model_label(cx);
        let model_ink = if self.picker == Some(Picker::Model) {
            theme.text
        } else {
            theme.text_secondary
        };
        let mode = self.runtime_mode;
        let mode_open = self.picker == Some(Picker::Permissions);
        let chip_ink = if mode_open {
            theme.text
        } else {
            theme.text_secondary
        };
        let draft = quick_prompt_mode(self.prompt.read(cx).text().trim()).1;
        let can_submit = self.can_submit(cx);
        let status = self.error.clone().or_else(|| self.start_error.clone());
        let adding = self.adding;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(FOOTER_GAP))
            .border_t_1()
            .border_color(theme.stroke_separator)
            .px(px(FOOTER_X))
            .py(px(FOOTER_Y))
            .child(self.plus_button(theme, cx))
            .child(
                self.chip(
                    "quick-model",
                    Picker::Model,
                    "Model",
                    model_label.clone(),
                    theme,
                    cx,
                )
                .tooltip(tooltip("Model (⌘.)"))
                .max_w(gpui::relative(PROJECT_MAX))
                .children(model.map(|harness| harness_mark(&harness, px(CHIP_ICON), model_ink)))
                .child(div().min_w_0().truncate().child(model_label))
                .child(
                    div().flex_none().opacity(CHEVRON_OPACITY).child(Icon::new(
                        HugeIcon::ChevronDown,
                        px(CHEVRON),
                        model_ink,
                    )),
                ),
            )
            .child(
                self.chip(
                    "quick-permissions",
                    Picker::Permissions,
                    "Permissions",
                    runtime_mode_label(mode),
                    theme,
                    cx,
                )
                .tooltip(tooltip("Permissions"))
                .child(
                    div().flex_none().child(
                        Icon::new(
                            mode_icon(mode),
                            px(CHIP_ICON),
                            mode_ink(mode, chip_ink, theme),
                        )
                        .stroke(1.75),
                    ),
                )
                .child(div().min_w_0().truncate().child(runtime_mode_label(mode)))
                .child(
                    div().flex_none().opacity(CHEVRON_OPACITY).child(Icon::new(
                        HugeIcon::ChevronDown,
                        px(CHEVRON),
                        chip_ink,
                    )),
                ),
            )
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(HINTS_GAP))
                    .text_step(META)
                    .text_color(theme.text_tertiary)
                    .map(|hints| match status {
                        _ if adding => hints.child(
                            div()
                                .id("quick-adding")
                                .debug_selector(|| "quick-adding".to_owned())
                                .role(gpui::Role::Status)
                                .child(ADDING),
                        ),
                        Some(error) => hints
                            .child(
                                div()
                                    .id("quick-error")
                                    .debug_selector(|| "quick-error".to_owned())
                                    .max_w(px(ERROR_MAX))
                                    .truncate()
                                    .text_color(theme.failed)
                                    .tooltip(tooltip(error.clone()))
                                    .child(error),
                            )
                            .when(self.waiting_for_models, |hints| {
                                hints.child(
                                    minicode_ui::Button::secondary("quick-model-retry", "Retry")
                                        .on_click(
                                            cx.listener(|quick, _, _, cx| quick.retry_models(cx)),
                                        ),
                                )
                            }),
                        None => hints
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(KEY_GAP))
                                    .child(kbd("↵", theme))
                                    .child("start"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(KEY_GAP))
                                    .child(kbd("⌘↵", theme))
                                    .child("start and open"),
                            ),
                    })
                    .child(
                        div()
                            .id("quick-start")
                            .debug_selector(|| "quick-start".to_owned())
                            .named(
                                gpui::Role::Button,
                                if draft { "Save draft" } else { "Start" },
                            )
                            .rounded(RADIUS_DESKTOP.sm)
                            .bg(theme.accent)
                            .px(px(START_X))
                            .py(px(START_Y))
                            .text_step(SMALL)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.on_accent)
                            .when(!can_submit, |button| button.opacity(DISABLED))
                            .when(can_submit, |button| {
                                button.reachable(minicode_outline(theme)).on_click(
                                    cx.listener(|quick, _, _, cx| quick.submit(false, cx)),
                                )
                            })
                            .child(if draft { "Save draft" } else { "Start" }),
                    ),
            )
    }

    fn commands(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let matches = self.option_count(cx) > 0;
        div()
            .debug_selector(|| "quick-commands".to_owned())
            .relative()
            .children(minicode_ui::locator::surface(
                cx,
                "quick-commands",
                "Commands",
            ))
            .flex_none()
            .border_t_1()
            .border_color(theme.stroke_separator)
            .p(px(LIST_PAD))
            .when(!matches, |list| {
                list.child(
                    div()
                        .p(px(EMPTY_PAD))
                        .text_step(SMALL)
                        .text_color(theme.text_tertiary)
                        .child("No matching commands"),
                )
            })
            .when(matches, |list| {
                list.child(
                    option_row("quick-command-draft".into(), self.highlight == 0, theme)
                        .flex_col()
                        .items_start()
                        .gap(px(OPTION_STACK_GAP))
                        .on_hover(cx.listener(|quick, hovered: &bool, _, cx| {
                            if *hovered {
                                quick.highlight = 0;
                                cx.notify();
                            }
                        }))
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                        .on_click(cx.listener(|quick, _, _, cx| quick.choose(0, cx)))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(COMMAND_GAP))
                                .child(Icon::new(
                                    HugeIcon::CircleDashed,
                                    px(COMMAND_ICON),
                                    theme.text_tertiary,
                                ))
                                .child("Draft"),
                        )
                        .child(
                            div()
                                .text_step(META)
                                .text_color(theme.text_tertiary)
                                .child(DRAFT_DESCRIPTION),
                        ),
                )
            })
            .into_any_element()
    }

    fn permissions(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let current = self.runtime_mode;
        let hover = theme.fill_hover;
        div()
            .debug_selector(|| "quick-permissions-list".to_owned())
            .min_h_0()
            .border_t_1()
            .border_color(theme.stroke_separator)
            .p(px(LIST_PAD))
            .children(RUNTIME_MODES.iter().enumerate().map(|(index, mode)| {
                let mode = *mode;
                let active = self.highlight == index;
                let ink = if active {
                    theme.text
                } else {
                    theme.text_secondary
                };
                let id = SharedString::from(format!("quick-mode-{index}"));
                div()
                    .id(id.clone())
                    .debug_selector(move || id.to_string())
                    .role(gpui::Role::ListBoxOption)
                    .flex()
                    .w_full()
                    .items_center()
                    .gap(px(MODE_GAP))
                    .rounded(RADIUS_DESKTOP.md)
                    .px(px(MODE_X))
                    .py(px(MODE_Y))
                    .text_color(ink)
                    .when(active, |row| row.bg(theme.fill_selected))
                    .when(!active, move |row| row.hover(move |row| row.bg(hover)))
                    .on_hover(cx.listener(move |quick, hovered: &bool, _, cx| {
                        if *hovered {
                            quick.highlight = index;
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .cursor_pointer()
                    .on_click(cx.listener(move |quick, _, window, cx| {
                        quick.choose(index, cx);
                        quick.focus_prompt(window, cx);
                    }))
                    .child(
                        div().flex_none().child(
                            Icon::new(mode_icon(mode), px(MODE_ICON), mode_ink(mode, ink, theme))
                                .stroke(1.75),
                        ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_step(TEXT)
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(runtime_mode_label(mode)),
                            )
                            .child(
                                div()
                                    .mt(px(MODE_HINT_TOP))
                                    .text_step(META)
                                    .text_color(theme.text_tertiary)
                                    .child(runtime_mode_hint(mode)),
                            ),
                    )
                    .when(current == mode, |row| {
                        row.child(div().flex_none().child(Icon::new(
                            HugeIcon::Check,
                            px(CHECK),
                            theme.accent,
                        )))
                    })
            }))
            .into_any_element()
    }

    fn project_list(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let query = self.query.read(cx).text().to_owned();
        let options: Vec<QuickProject> = filter_quick_projects(&self.projects, &query)
            .into_iter()
            .cloned()
            .collect();
        div()
            .debug_selector(|| "quick-projects".to_owned())
            .flex()
            .flex_col()
            .min_h_0()
            .border_t_1()
            .border_color(theme.stroke_separator)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(HEADER_GAP))
                    .px(px(SEARCH_X))
                    .py(px(SEARCH_Y))
                    .text_step(TEXT)
                    .text_color(theme.text)
                    .child(Icon::new(
                        HugeIcon::Search,
                        px(SEARCH_ICON),
                        theme.text_tertiary,
                    ))
                    .child(div().flex_1().min_w_0().child(self.query.clone())),
            )
            .child(
                div()
                    .id("quick-project-list")
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .max_h(px(PROJECTS_MAX))
                    .overflow_y_scroll()
                    .track_scroll(&self.project_scroll)
                    .px(px(LIST_PAD))
                    .pb(px(LIST_PAD))
                    .when(options.is_empty(), |list| {
                        list.child(
                            div()
                                .p(px(EMPTY_PAD))
                                .text_step(SMALL)
                                .text_color(theme.text_tertiary)
                                .child("No matches"),
                        )
                    })
                    .children(options.into_iter().enumerate().map(|(index, project)| {
                        option_row(
                            SharedString::from(format!("quick-project-{index}")),
                            self.highlight == index,
                            theme,
                        )
                        .items_center()
                        .gap(px(OPTION_GAP))
                        .on_hover(cx.listener(move |quick, hovered: &bool, _, cx| {
                            if *hovered {
                                quick.highlight = index;
                                cx.notify();
                            }
                        }))
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                        .on_click(cx.listener(move |quick, _, window, cx| {
                            quick.choose(index, cx);
                            quick.focus_prompt(window, cx);
                        }))
                        .children(project_mark(
                            &project.mark,
                            px(MARK),
                            MarkPlace::Leading,
                            cx,
                        ))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(project_name(&project.cwd).to_owned()),
                        )
                        .child(
                            div()
                                .ml_auto()
                                .min_w_0()
                                .truncate()
                                .pl(px(PARENT_GAP))
                                .text_step(META)
                                .text_color(theme.text_faint)
                                .child(pretty_parent(&project.cwd)),
                        )
                    })),
            )
            .into_any_element()
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let key = keystroke.key.as_str();
        let plain = !keystroke.modifiers.modified();
        if key == "escape" {
            self.escape(window, cx);
        } else if keystroke.modifiers.platform && key == "p" {
            self.open_picker(Picker::Project, window, cx);
        } else if keystroke.modifiers.platform && key == "." && self.model_picker().is_some() {
            self.open_picker(Picker::Model, window, cx);
        } else if plain && matches!(key, "up" | "down") && self.lists_options() {
            self.step(if key == "down" { 1 } else { -1 }, cx);
        } else if plain && key == "tab" && self.picker == Some(Picker::Commands) {
            if self.option_count(cx) == 0 {
                return;
            }
            self.choose(self.highlight, cx);
        } else if plain
            && matches!(key, "enter" | "space")
            && self.picker == Some(Picker::Permissions)
        {
            self.choose(self.highlight, cx);
            self.focus_prompt(window, cx);
        } else {
            return;
        }
        cx.stop_propagation();
    }

    fn lists_options(&self) -> bool {
        self.picker
            .is_some_and(|picker| !matches!(picker, Picker::Model | Picker::Attachments))
    }

    fn fit_window(&self, height: f32, window: &mut Window, cx: &mut Context<Self>) {
        if minicode_ui::screenshot::capturing(cx) {
            return;
        }
        if height <= 0. {
            return;
        }
        let height = px(height).min(px(MAX_HEIGHT));
        if (window.bounds().size.height - height).abs() <= px(FIT_TOLERANCE) {
            return;
        }
        cx.defer_in(window, move |_, window, _| {
            minicode_platform::fit_keeping_top(window, size(px(WIDTH), height));
        });
    }
}

impl Render for QuickComposer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let frame = self.motion.sample(
            self.picker,
            self.card
                .bounds()
                .map(|bounds| f32::from(bounds.size.height) + 2.),
            cx.background_executor().now(),
            minicode_ui::motion::still(cx).is_some(),
        );
        if frame.active {
            let _ = minicode_ui::motion::request(minicode_ui::motion::Rate::Smooth, window, cx);
        }
        self.fit_window(frame.height, window, cx);
        let picker = match self.picker {
            Some(Picker::Commands) => Some(self.commands(&theme, cx)),
            Some(Picker::Permissions) => Some(self.permissions(&theme, cx)),
            Some(Picker::Project) => Some(self.project_list(&theme, cx)),
            Some(Picker::Model) => self
                .model_picker()
                .map(|picker| picker.clone().into_any_element()),
            Some(Picker::Attachments) | None => None,
        };
        let chips = self.attachment_chips(&theme, cx);
        let menu = self.attach_menu(&theme, cx);
        let drop = self.drop_overlay(&theme, cx);
        let photo = self.photo_viewer(&theme, window, cx);
        let grip = theme.fill_strong;
        let grip_hover = theme.text_faint;
        let close_hover = theme.fill_hover;
        div().root_type().size_full().flex().flex_col().child(
            div()
                .debug_selector(|| "quick-composer-frame".to_owned())
                .w_full()
                .flex_none()
                .overflow_hidden()
                .when(frame.active, |card| card.h(px(frame.height)))
                .child(
                    div()
                        .id("quick-composer")
                        .debug_selector(|| "quick-composer".to_owned())
                        .key_context("QuickComposer")
                        .track_focus(&self.focus)
                        .capture_action(cx.listener(|quick, _: &Submit, window, cx| {
                            if quick.picker == Some(Picker::Project) {
                                quick.choose(quick.highlight, cx);
                                quick.focus_prompt(window, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .capture_action(cx.listener(|quick, _: &Up, _, cx| {
                            if quick.lists_options() {
                                quick.step(-1, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .capture_action(cx.listener(|quick, _: &Down, _, cx| {
                            if quick.lists_options() {
                                quick.step(1, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .capture_action(cx.listener(|quick, _: &Paste, _, cx| {
                            if quick.paste(cx) {
                                cx.stop_propagation();
                            }
                        }))
                        .capture_key_down(cx.listener(Self::key_down))
                        .on_key_down(minicode_ui::focus::traverse)
                        .relative()
                        .children(minicode_ui::locator::surface(
                            cx,
                            "quick-composer",
                            "Quick Composer",
                        ))
                        .flex()
                        .flex_col()
                        .flex_none()
                        .w_full()
                        .max_h(px(MAX_HEIGHT))
                        .overflow_hidden()
                        .rounded(RADIUS_DESKTOP.xl)
                        .border_1()
                        .border_color(theme.stroke_control)
                        .bg(theme.bg.opacity(CARD_TINT))
                        .text_color(theme.text)
                        .child(self.card.probe())
                        .child(
                            div()
                                .id("quick-grip")
                                .group("quick-grip")
                                .tooltip(tooltip("Drag to move"))
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .h(px(HANDLE_HEIGHT))
                                .flex()
                                .justify_center()
                                .pt(px(HANDLE_TOP))
                                .cursor_grab()
                                .on_mouse_down(MouseButton::Left, |_, window, _| {
                                    window.prevent_default();
                                    window.start_window_move();
                                })
                                .child(
                                    div()
                                        .w(px(HANDLE_WIDTH))
                                        .h(px(HANDLE_THICKNESS))
                                        .rounded_full()
                                        .bg(grip)
                                        .group_hover("quick-grip", move |pill| pill.bg(grip_hover)),
                                ),
                        )
                        .child(self.header(&theme, cx))
                        .children(chips)
                        .child(
                            div()
                                .flex_none()
                                .pl(px(PROMPT_LEFT))
                                .pr(px(PROMPT_RIGHT))
                                .pt(px(PROMPT_TOP))
                                .pb(px(PROMPT_BOTTOM))
                                .text_step(PROMPT_TEXT)
                                .line_height(px(PROMPT_LINE))
                                .child(self.prompt.clone()),
                        )
                        .child(self.footer(&theme, cx))
                        .children(picker.map(|picker| {
                            div()
                                .flex()
                                .flex_col()
                                .min_h_0()
                                .opacity(frame.opacity)
                                .child(picker)
                        }))
                        .child(
                            div()
                                .id("quick-close")
                                .debug_selector(|| "quick-close".to_owned())
                                .named(gpui::Role::Button, "Close composer")
                                .reachable(minicode_outline(&theme))
                                .tooltip(tooltip("Close (Esc)"))
                                .absolute()
                                .right(px(CLOSE_RIGHT))
                                .top(px(CLOSE_TOP))
                                .size(px(CLOSE_SIZE))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(RADIUS_DESKTOP.xs)
                                .hover(move |button| button.bg(close_hover))
                                .on_click(cx.listener(|quick, _, _, cx| quick.dismiss(cx)))
                                .child(Icon::new(HugeIcon::X, px(CLOSE_ICON), theme.text_faint)),
                        )
                        .child(drop)
                        .children(menu)
                        .children(photo),
                ),
        )
    }
}
