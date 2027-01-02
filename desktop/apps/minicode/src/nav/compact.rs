use super::*;
use crate::workspace::machine_states::update_notice::{UPDATE_FAILED_DOT, UpdateMark, update_orb};
use minicode_ui::row_fill::row_fill;

struct Compact {
    id: &'static str,
    label: SharedString,
    icon: HugeIcon,
    active: bool,
    destination: bool,
    glyph: Option<gpui::AnyElement>,
}

fn compact_action(
    action: Compact,
    on_click: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> gpui::Stateful<gpui::Div> {
    let id = ElementId::Name(action.id.into());
    let handle = focus::tab_stop(id.clone(), window, cx);
    let ring = handle
        .is_focus_visible(window)
        .then(|| focus::ring(RADIUS_DESKTOP.sm, px(0.), theme.accent));
    let ink = if action.active {
        theme.text
    } else {
        theme.text_tertiary
    };
    let on_click = std::rc::Rc::new(on_click);
    let on_key = on_click.clone();
    let shown = action.active && action.destination;
    let locator = locator(
        cx,
        Target::Press,
        Some(action.id.into()),
        action.label.clone(),
    );
    div()
        .id(id)
        .named(Role::Button, action.label.clone())
        .group(action.id)
        .relative()
        .track_button(&handle)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(COMPACT_ACTION))
        .rounded(RADIUS_DESKTOP.sm)
        .child(
            row_fill()
                .rounded(RADIUS_DESKTOP.sm)
                .when(action.active, |fill| fill.bg(theme.fill_selected))
                .when(!action.active, |fill| {
                    fill.group_hover(action.id, |style| style.bg(theme.fill_control))
                }),
        )
        .when(action.destination, |button| {
            button.aria_selected(action.active)
        })
        .when(shown, |button| button.cursor_default())
        .tooltip(tooltip(action.label))
        .child(action.glyph.unwrap_or_else(|| {
            Icon::new(action.icon, px(ROW_ICON), ink)
                .group_hover_color(action.id, theme.text)
                .into_any_element()
        }))
        .on_click(cx.listener(move |workspace, _, window, cx| {
            if !shown {
                on_click(workspace, window, cx)
            }
        }))
        .on_key_down(
            cx.listener(move |workspace, event: &gpui::KeyDownEvent, window, cx| {
                if !shown && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    on_key(workspace, window, cx);
                }
            }),
        )
        .children(ring)
        .children(locator)
}

pub struct CompactState<'a> {
    pub order: &'a NavOrder,
    pub new_open: bool,
    pub inbox_open: bool,
    pub inbox_unseen: bool,
    pub automations_dot: Option<AutomationIssueKind>,
    pub notes_open: bool,
    pub automations_open: bool,
    pub jobs_open: bool,
    pub sessions_shown: bool,
    pub new_anchor: &'a AnchorSlot,
    pub title_bar_above: bool,
}

pub fn compact_rail(
    state: CompactState,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    let action = |id, label: &str, icon, active| Compact {
        id,
        label: label.to_owned().into(),
        icon,
        active,
        destination: false,
        glyph: None,
    };
    let destination = |id, label: &str, icon, active| Compact {
        destination: true,
        ..action(id, label, icon, active)
    };
    let expand = compact_action(
        action(
            "compact-expand",
            "Expand sidebar",
            HugeIcon::PanelLeft,
            false,
        ),
        |workspace, _, cx| workspace.toggle_project_rail(cx),
        theme,
        window,
        cx,
    );
    let shown = state.order.shown(true, cx);
    let mut rows = Vec::with_capacity(shown.len());
    for &entry in &shown {
        let row = match entry {
            NavAction::New => compact_action(
                action("compact-new", "New", HugeIcon::Plus, state.new_open),
                |workspace, window, cx| workspace.toggle_new_menu(window, cx),
                theme,
                window,
                cx,
            )
            .child(state.new_anchor.probe()),
            NavAction::Search => compact_action(
                action(
                    "compact-search",
                    &crate::shortcuts::with_shortcut("Search", "App: Search", cx),
                    HugeIcon::Search,
                    false,
                ),
                |workspace, window, cx| workspace.toggle_search(window, cx),
                theme,
                window,
                cx,
            ),
            NavAction::Jobs => compact_action(
                destination("compact-jobs", "Jobs", JOBS_ICON, state.jobs_open),
                |workspace, window, cx| workspace.open_jobs(window, cx),
                theme,
                window,
                cx,
            ),
            NavAction::Inbox => {
                let row = compact_action(
                    destination("compact-inbox", "Inbox", HugeIcon::Inbox, state.inbox_open),
                    |workspace, window, cx| workspace.open_inbox(window, cx),
                    theme,
                    window,
                    cx,
                );
                crate::workspace::inbox_menu::inbox_row(row, state.inbox_unseen, true, theme, cx)
            }
            NavAction::Notes => compact_action(
                destination(
                    "compact-notes",
                    "Notes",
                    HugeIcon::StickyNote,
                    state.notes_open,
                ),
                |workspace, window, cx| workspace.open_notes(window, cx),
                theme,
                window,
                cx,
            ),
            NavAction::Automations => {
                let row = compact_action(
                    destination(
                        "compact-automations",
                        "Automations",
                        minicode_ui::icon::AUTOMATION_ICON,
                        state.automations_open,
                    ),
                    |workspace, window, cx| workspace.open_automations(None, window, cx),
                    theme,
                    window,
                    cx,
                );
                crate::workspace::inbox_menu::automations_row(
                    row,
                    state.automations_dot,
                    true,
                    theme,
                )
            }
            NavAction::Sessions => compact_action(
                destination(
                    COMPACT_SESSIONS,
                    SESSIONS_GROUP,
                    HugeIcon::MessageMultiple,
                    state.sessions_shown,
                ),
                |workspace, window, cx| workspace.open_sessions(window, cx),
                theme,
                window,
                cx,
            ),
        };
        rows.push(state.order.row(entry, &shown, COMPACT_GAP, row, window, cx));
    }
    let update =
        crate::workspace::machine_states::update_notice::backend_update_label(cx).map(|update| {
            let glyph = (update.mark == UpdateMark::Updating)
                .then(|| update_orb("compact-backend-update-orb", cx).into_any_element());
            let button = compact_action(
                Compact {
                    id: "compact-backend-update",
                    label: update.label,
                    icon: HugeIcon::Download,
                    active: false,
                    destination: false,
                    glyph,
                },
                |workspace, window, cx| workspace.open_settings_page("machines", window, cx),
                theme,
                window,
                cx,
            );
            crate::workspace::inbox_menu::rail_dot(
                button,
                (update.mark == UpdateMark::Failed)
                    .then_some((theme.failed, Some(UPDATE_FAILED_DOT))),
                "compact-backend-update-dot",
                true,
            )
        });
    let settings = compact_action(
        action(
            "compact-settings",
            &crate::shortcuts::with_shortcut("Settings", "App: Settings", cx),
            HugeIcon::Settings,
            false,
        ),
        |workspace, window, cx| workspace.open_settings(window, cx),
        theme,
        window,
        cx,
    );
    div()
        .id("compact-rail")
        .children(minicode_ui::locator::surface(
            cx,
            "project-rail",
            "Projects",
        ))
        .debug_selector(|| "compact-rail".into())
        .named(Role::Navigation, PROJECT_SHORTCUTS)
        .relative()
        .flex()
        .flex_col()
        .items_center()
        .flex_none()
        .w(px(COMPACT_WIDTH))
        .h_full()
        .when(!state.title_bar_above, |rail| {
            rail.child(
                div()
                    .flex_none()
                    .w_full()
                    .h(px(HEADER_HEIGHT))
                    .border_b_1()
                    .border_color(theme.stroke_separator)
                    .titlebar_drag(),
            )
        })
        .child(
            div()
                .absolute()
                .top(px(if state.title_bar_above {
                    0.
                } else {
                    HEADER_HEIGHT
                }))
                .bottom_0()
                .right_0()
                .w(px(1.))
                .bg(theme.stroke_separator),
        )
        .child(
            state.order.track(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .items_center()
                    .w_full()
                    .gap(px(COMPACT_GAP))
                    .py(px(COMPACT_GAP))
                    .child(expand)
                    .children(rows),
                cx,
            ),
        )
        .child(div().flex_1().min_h(px(COMPACT_SPACER)))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .items_center()
                .w_full()
                .gap(px(COMPACT_BOTTOM_GAP))
                .py(px(COMPACT_GAP))
                .child(crate::notice::cards::background::hidden_work(
                    true, window, cx,
                ))
                .children(update)
                .child(settings),
        )
}
