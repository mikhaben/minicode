use gpui::{
    AnyElement, App, ClickEvent, Context, ElementId, Entity, FontWeight, MouseButton,
    MouseDownEvent, Role, SharedString, Window, div, prelude::*, px, relative,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::focus::TracksButton;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::row_fill::{ROW_FILL_GROUP, row_fill};
use minicode_ui::tooltip::tooltip;
use minicode_ui::{
    Field, IconButton, IconButtonSize, MascotGlyph, Orb, OrbState, focus, orb_family, paint_color,
};

use super::{
    GLYPH_SLOT, GROUP_PAD_X, LABEL_LEADING, LABEL_TEXT, RESTING_OPACITY, ROW_GAP, ROW_HEIGHT,
    ROW_PAD_X, SECTION_GAP, SECTION_TEXT,
};
use crate::project_appearance::{MarkPlace, project_mark};
use crate::workspace::Workspace;

mod presentation;
mod stats;
use crate::workspace::project_rail::{RailGroup, RailModel, RailProject};
use minicode_ui::type_scale::{PX_11, TextStep, TypeScaled};

const FOLDER_GLYPH: f32 = 14.;
const MASCOT: f32 = 12.;
const PROJECT_MARK: f32 = 14.;
const OPTIONS_ICON: f32 = 16.;
const PIN_ICON: f32 = 14.;
const ADD_ICON: f32 = 14.;
const SECTION_GAP_BELOW: f32 = 8.;
const GROUP_GAP_BELOW: f32 = 6.;
const GROUP_PAD: f32 = 4.;
pub(crate) const PROJECT_ROW_GAP: f32 = 1.;
const EMPTY_TEXT: TextStep = PX_11;
const EMPTY_PAD_X: f32 = 16.;
const OPTIONS_INSET: f32 = 4.;
const RENAME_PAD_X: f32 = 4.;
const NO_PROJECTS: &str = "No projects yet";
const ALL_PROJECTS: &str = "All projects";

fn header(
    label: &'static str,
    accessory: Option<AnyElement>,
    add_group: bool,
    theme: &Theme,
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    let add = add_group.then(|| {
        IconButton::new(
            "new-project-group",
            HugeIcon::FolderPlus,
            px(ADD_ICON),
            "New project group",
        )
        .size(IconButtonSize::Small)
        .on_click(cx.listener(|workspace, event: &ClickEvent, _, cx| {
            workspace.create_project_group(None, event.position(), cx);
        }))
    });
    div()
        .flex()
        .items_center()
        .gap(px(SECTION_GAP))
        .px(px(12.))
        .pt(px(4.))
        .pb(px(6.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .px(px(4.))
                .truncate()
                .text_step(SECTION_TEXT)
                .line_height(px(16.))
                .text_color(theme.text_tertiary)
                .child(label),
        )
        .children(accessory)
        .children(add)
}

fn label(text: SharedString, dim: bool) -> impl IntoElement {
    div()
        .flex_1()
        .min_w_0()
        .truncate()
        .when(dim, |label| label.opacity(RESTING_OPACITY))
        .text_step(LABEL_TEXT)
        .line_height(relative(LABEL_LEADING))
        .font_weight(FontWeight::MEDIUM)
        .child(text)
}

fn glyph_slot(dim: bool) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(GLYPH_SLOT))
        .when(dim, |slot| slot.opacity(RESTING_OPACITY))
}

fn hover_revealed(group: &'static str, shown: bool, button: IconButton) -> gpui::Div {
    div()
        .absolute()
        .opacity(if shown { 1. } else { 0. })
        .group_hover(group, |style| style.opacity(1.))
        .child(button)
}

fn options_button(
    id: ElementId,
    group: &'static str,
    label: &'static str,
    shown: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Div {
    hover_revealed(
        group,
        shown,
        IconButton::new(id, HugeIcon::MoreHorizontal, px(OPTIONS_ICON), label)
            .size(IconButtonSize::Medium)
            .on_click(move |event, window, cx| {
                cx.stop_propagation();
                on_click(event, window, cx);
            }),
    )
    .right(px(OPTIONS_INSET))
    .top(px(
        (ROW_HEIGHT - IconButtonSize::Medium.side().as_f32()) / 2.
    ))
}

fn all_projects(
    selected: bool,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let id = ElementId::Name("rail-all-projects".into());
    let handle = focus::tab_stop(id.clone(), window, cx);
    let ring = handle
        .is_focus_visible(window)
        .then(|| focus::ring(RADIUS_DESKTOP.sm, px(0.), theme.accent));
    div()
        .id(id)
        .relative()
        .children(minicode_ui::locator::locator(
            cx,
            minicode_ui::locator::Target::Press,
            Some("rail-all-projects".into()),
            ALL_PROJECTS.into(),
        ))
        .track_button(&handle)
        .flex()
        .items_center()
        .gap(px(ROW_GAP))
        .h(px(ROW_HEIGHT))
        .px(px(ROW_PAD_X))
        .rounded(RADIUS_DESKTOP.sm)
        .text_color(theme.text)
        .cursor_pointer()
        .group(ROW_FILL_GROUP)
        .child(
            row_fill()
                .rounded(RADIUS_DESKTOP.sm)
                .when(selected, |fill| fill.bg(theme.fill_selected))
                .when(!selected, |fill| {
                    fill.group_hover(ROW_FILL_GROUP, |style| style.bg(theme.fill_subtle))
                }),
        )
        .child(glyph_slot(!selected).child(Icon::new(
            HugeIcon::Folder,
            px(FOLDER_GLYPH),
            theme.text,
        )))
        .child(label(ALL_PROJECTS.into(), !selected))
        .on_click(
            cx.listener(|workspace, _, window, cx| workspace.navigate_project(None, window, cx)),
        )
        .on_key_down(
            cx.listener(|workspace, event: &gpui::KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    workspace.navigate_project(None, window, cx);
                }
            }),
        )
        .children(ring)
        .into_any_element()
}

fn project_card(
    project: &RailProject,
    visible: &stats::Visible,
    inactive: bool,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let selected = project.selected && !inactive;
    let remote_name = project
        .remote
        .as_ref()
        .and_then(|remote| remote.name.as_deref());
    let accessible = format!(
        "{}{}{}",
        project.label,
        remote_name
            .map(|name| format!(" on {name}"))
            .unwrap_or_default(),
        project
            .mute_status
            .as_ref()
            .map(|status| format!(", {status}"))
            .unwrap_or_default()
    );
    let title = format!(
        "{}{}{}",
        crate::scope::host_path(&project.path).1,
        project
            .remote
            .as_ref()
            .map(|remote| format!(
                " on {} ({})",
                remote.name.as_deref().unwrap_or("another machine"),
                remote.connection
            ))
            .unwrap_or_default(),
        project
            .mute_status
            .as_ref()
            .map(|status| format!("\n{status}"))
            .unwrap_or_default()
    );
    let selector = format!("rail-project-{}", project.path);
    let id = ElementId::Name(selector.clone().into());
    let handle = focus::tab_stop(id.clone(), window, cx);
    let ring = handle
        .is_focus_visible(window)
        .then(|| focus::ring(RADIUS_DESKTOP.sm, px(0.), theme.accent));
    let group = "rail-project";
    let click_focus = handle.clone();
    let key_focus = handle.clone();
    let keyboard_inside = handle.contains_focused(window, cx) && window.last_input_was_keyboard();
    let anchor = minicode_ui::popover::AnchorSlot::default();
    let key_anchor = anchor.clone();
    let (open, keyed, pin, menu, more) = (
        project.path.clone(),
        project.path.clone(),
        project.path.clone(),
        project.path.clone(),
        project.path.clone(),
    );
    let pin_icon = if project.pinned {
        HugeIcon::PinOff
    } else {
        HugeIcon::Pin
    };
    let pin_label = if project.pinned {
        "Unpin project"
    } else {
        "Pin project"
    };
    let drag = &project.drag;
    let still = !drag.reordering;
    let shift = px(drag.shift);
    if drag.moving {
        window.request_animation_frame();
    }
    div()
        .id(id)
        .debug_selector(move || selector)
        .group(group)
        .relative()
        .top(shift)
        .child(anchor.probe())
        .child(visible.probe(project.path.clone()))
        .children(minicode_ui::locator::locator(
            cx,
            minicode_ui::locator::Target::Press,
            Some(format!("project-{}", project.path).into()),
            format!("Project {}", project.label).into(),
        ))
        .track_button(&handle)
        .named(Role::Button, accessible)
        .tooltip(tooltip(title))
        .flex()
        .items_center()
        .gap(px(ROW_GAP))
        .h(px(ROW_HEIGHT))
        .px(px(ROW_PAD_X))
        .rounded(RADIUS_DESKTOP.sm)
        .text_color(theme.text)
        .child(
            row_fill()
                .rounded(RADIUS_DESKTOP.sm)
                .when(selected, |fill| fill.bg(theme.fill_selected))
                .when(drag.dragging && !selected, |fill| {
                    fill.bg(theme.fill_subtle)
                })
                .when(still && !selected, |fill| {
                    fill.group_hover(group, |style| style.bg(theme.fill_subtle))
                }),
        )
        .child(
            glyph_slot(!selected && still)
                .when(still, |slot| {
                    slot.group_hover(group, |style| style.opacity(0.))
                })
                .children(if project.busy {
                    let selector = format!("rail-project-orb-{}", project.path);
                    Some(
                        div()
                            .relative()
                            .debug_selector({
                                let selector = selector.clone();
                                move || selector
                            })
                            .size(px(PROJECT_MARK))
                            .children(minicode_ui::locator::surface(
                                cx,
                                selector.clone(),
                                "Working",
                            ))
                            .child(
                                Orb::new(selector)
                                    .state(OrbState::Working)
                                    .size(px(PROJECT_MARK))
                                    .family(orb_family(cx)),
                            )
                            .into_any_element(),
                    )
                } else {
                    project_mark(&project.mark, px(PROJECT_MARK), MarkPlace::Sidebar, cx)
                }),
        )
        .child(label(project.label.clone().into(), !selected))
        .children(
            project
                .machine_badges
                .iter()
                .cloned()
                .map(|badge| badge.focused(&handle)),
        )
        .children(presentation::mute(project, theme))
        .children(project.counts.map(|(additions, deletions)| {
            let selector = format!("rail-project-stats-{}", project.path);
            div()
                .debug_selector(move || selector)
                .flex()
                .flex_none()
                .gap(px(4.))
                .text_step(PX_11)
                .font_weight(FontWeight::SEMIBOLD)
                .font_features(minicode_ui::text::tabular_nums())
                .when(handle.contains_focused(window, cx), |stats| {
                    stats.invisible()
                })
                .when(still, |stats| {
                    stats.group_hover(group, |stats| stats.invisible())
                })
                .children((additions > 0).then(|| {
                    div().text_color(theme.done).child(format!(
                        "+{}",
                        minicode_source_control::diff_view::grouped(additions)
                    ))
                }))
                .children((deletions > 0).then(|| {
                    div().text_color(theme.failed).child(format!(
                        "-{}",
                        minicode_source_control::diff_view::grouped(deletions)
                    ))
                }))
        }))
        .child(
            hover_revealed(
                group,
                false,
                IconButton::new(
                    ElementId::Name(format!("pin-{}", project.path).into()),
                    pin_icon,
                    px(PIN_ICON),
                    pin_label,
                )
                .size(IconButtonSize::Tiny)
                .on_click(cx.listener(move |workspace, _, _, cx| {
                    cx.stop_propagation();
                    workspace.toggle_project_pin(&pin, cx);
                })),
            )
            .left(px(ROW_PAD_X))
            .top(px((ROW_HEIGHT - GLYPH_SLOT) / 2.))
            .when(!still, |pin| pin.invisible()),
        )
        .child(
            options_button(
                ElementId::Name(format!("options-{}", project.path).into()),
                group,
                "Project options",
                keyboard_inside,
                {
                    let workspace = cx.entity().downgrade();
                    move |event, window, cx| {
                        let _ = workspace.update(cx, |workspace, cx| {
                            workspace.open_project_menu(&more, event.position(), window, cx)
                        });
                    }
                },
            )
            .top(px(
                (ROW_HEIGHT - IconButtonSize::Medium.side().as_f32()) / 2.
            ))
            .when(!still, |options| options.invisible()),
        )
        .on_click(cx.listener(move |workspace, _, window, cx| {
            workspace.navigate_project(Some(&open), window, cx);
            click_focus.focus(window, cx);
        }))
        .on_key_down(
            cx.listener(move |workspace, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "contextmenu"
                    || event.keystroke.key == "f10" && event.keystroke.modifiers.shift
                {
                    cx.stop_propagation();
                    let bounds = key_anchor
                        .bounds()
                        .expect("the focused project card was laid out");
                    workspace.open_project_menu(&keyed, bounds.bottom_left(), window, cx);
                } else if matches!(event.keystroke.key.as_str(), "enter" | "space")
                    && key_focus.is_focused(window)
                {
                    workspace.navigate_project(Some(&keyed), window, cx);
                }
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |workspace, event: &MouseDownEvent, window, cx| {
                workspace.open_project_menu(&menu, event.position, window, cx)
            }),
        )
        .children(ring)
        .map(|row| crate::workspace::project_rail::drag::attach(row, &project.path, drag, cx))
        .into_any_element()
}

fn group_section(
    group: &RailGroup,
    visible: &stats::Visible,
    renaming: Option<Entity<Field>>,
    inactive: bool,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let expanded = !group.collapsed;
    let hover = "rail-project-group";
    let (toggle, menu, more) = (group.id.clone(), group.id.clone(), group.id.clone());
    let resting = if expanded {
        Icon::new(HugeIcon::ChevronDown, px(FOLDER_GLYPH), theme.text).into_any_element()
    } else {
        MascotGlyph::new(group.mascot, px(MASCOT), paint_color(&group.color)).into_any_element()
    };
    let hovered = if expanded {
        HugeIcon::ChevronDown
    } else {
        HugeIcon::ChevronRight
    };
    let renaming_now = renaming.is_some();
    let name = match renaming {
        Some(field) => div()
            .id("project-group-rename")
            .flex_1()
            .min_w_0()
            .px(px(RENAME_PAD_X))
            .rounded(RADIUS_DESKTOP.xs)
            .bg(theme.fill_control)
            .text_step(LABEL_TEXT)
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|workspace, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    workspace.finish_group_rename(false, cx);
                }
            }))
            .child(field)
            .into_any_element(),
        None => label(group.name.clone().into(), true).into_any_element(),
    };
    let count = match group.projects.len() {
        1 => "1 project".to_owned(),
        count => format!("{count} projects"),
    };
    let header_id = ElementId::Name(format!("rail-group-{}", group.id).into());
    let handle = focus::tab_stop(header_id.clone(), window, cx);
    let keyboard_inside = handle.contains_focused(window, cx) && window.last_input_was_keyboard();
    let ring = handle
        .is_focus_visible(window)
        .then(|| focus::ring(RADIUS_DESKTOP.sm, px(0.), theme.accent));
    let header_selector = format!("rail-group-{}", group.id);
    let header = div()
        .id(header_id)
        .debug_selector(move || header_selector)
        .group(hover)
        .relative()
        .named(
            Role::Button,
            SharedString::from(format!("{}, {count}", group.name)),
        )
        .aria_expanded(expanded)
        .track_button(&handle)
        .cursor_default()
        .when(!renaming_now, |header| {
            header.tooltip(tooltip(format!("{} · {count}", group.name)))
        })
        .flex()
        .items_center()
        .gap(px(ROW_GAP))
        .h(px(ROW_HEIGHT))
        .px(px(ROW_PAD_X))
        .rounded(RADIUS_DESKTOP.sm)
        .text_color(theme.text)
        .child(
            row_fill()
                .rounded(RADIUS_DESKTOP.sm)
                .group_hover(hover, |style| style.bg(theme.fill_subtle)),
        )
        .child(
            glyph_slot(true)
                .relative()
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .group_hover(hover, |style| style.opacity(0.))
                        .child(resting),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(0.)
                        .group_hover(hover, |style| style.opacity(1.))
                        .child(Icon::new(hovered, px(FOLDER_GLYPH), theme.text)),
                ),
        )
        .child(name)
        .child(options_button(
            ElementId::Name(format!("group-options-{}", group.id).into()),
            hover,
            "Group options",
            keyboard_inside,
            {
                let workspace = cx.entity().downgrade();
                move |event, _, cx| {
                    let _ = workspace.update(cx, |workspace, cx| {
                        workspace.open_group_menu(&more, event.position(), cx)
                    });
                }
            },
        ))
        .children(ring)
        .on_click(
            cx.listener(move |workspace, _, _, cx| workspace.toggle_group_collapsed(&toggle, cx)),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |workspace, event: &MouseDownEvent, _, cx| {
                workspace.open_group_menu(&menu, event.position, cx)
            }),
        );
    let items = expanded.then(|| {
        div()
            .flex()
            .flex_col()
            .gap(px(PROJECT_ROW_GAP))
            .p(px(GROUP_PAD))
            .children(
                group
                    .projects
                    .iter()
                    .map(|project| project_card(project, visible, inactive, theme, window, cx))
                    .collect::<Vec<_>>(),
            )
    });
    div()
        .flex_none()
        .overflow_hidden()
        .rounded(RADIUS_DESKTOP.sm)
        .when(expanded, |section| {
            section.mb(px(GROUP_GAP_BELOW)).bg(theme.fill_subtle)
        })
        .child(header)
        .children(items)
        .into_any_element()
}

pub struct ProjectsView {
    pub model: RailModel,
    pub renaming: Option<(String, Entity<Field>)>,
    pub inactive: bool,
}

pub fn project_sections(
    view: ProjectsView,
    scope: Option<AnyElement>,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    let ProjectsView {
        model,
        renaming,
        inactive,
    } = view;
    let visible = stats::Visible::default();
    let rows = |projects: &[RailProject], window: &mut Window, cx: &mut Context<Workspace>| {
        projects
            .iter()
            .map(|project| project_card(project, &visible, inactive, theme, window, cx))
            .collect::<Vec<_>>()
    };
    let pinned = (!model.pinned.is_empty()).then(|| {
        div()
            .flex_none()
            .mb(px(SECTION_GAP_BELOW))
            .child(header("Pinned", None, false, theme, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(PROJECT_ROW_GAP))
                    .px(px(GROUP_PAD_X))
                    .children(rows(&model.pinned, window, cx)),
            )
    });
    let groups = (!model.groups.is_empty()).then(|| {
        let sections = model
            .groups
            .iter()
            .map(|group| {
                let field = renaming
                    .as_ref()
                    .filter(|(id, _)| *id == group.id)
                    .map(|(_, field)| field.clone());
                group_section(group, &visible, field, inactive, theme, window, cx)
            })
            .collect::<Vec<_>>();
        div()
            .flex_none()
            .mb(px(SECTION_GAP_BELOW))
            .child(header("Groups", None, true, theme, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(PROJECT_ROW_GAP))
                    .px(px(GROUP_PAD_X))
                    .children(sections),
            )
    });
    let empty = model.empty.then(|| {
        div()
            .px(px(EMPTY_PAD_X))
            .pb(px(4.))
            .text_step(EMPTY_TEXT)
            .line_height(relative(1.25))
            .text_color(theme.text_faint)
            .child(NO_PROJECTS)
    });
    let all = all_projects(model.all_selected && !inactive, theme, window, cx);
    let flat = rows(&model.projects, window, cx);
    let projects = div()
        .flex_none()
        .mb(px(SECTION_GAP_BELOW))
        .child(header("Projects", scope, false, theme, cx))
        .children(empty)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(PROJECT_ROW_GAP))
                .px(px(GROUP_PAD_X))
                .child(all)
                .children(flat),
        );
    div()
        .id("rail-projects")
        .on_scroll_wheel(
            cx.listener(|workspace, event: &gpui::ScrollWheelEvent, _, cx| {
                if !crate::workspace::touch_without_scroll(event) {
                    workspace.close_rail_menu_on_scroll(cx)
                }
            }),
        )
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .pb(px(8.))
        .children(pinned)
        .children(groups)
        .child(projects)
        .child(visible.commit(cx))
}
