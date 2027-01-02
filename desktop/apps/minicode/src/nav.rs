use gpui::{
    AnyElement, Context, Div, ElementId, FontWeight, Role, SharedString, Stateful, Window, div,
    prelude::*, px, relative,
};
use minicode_connection::minicode_protocol::automations::AutomationIssueKind;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::IconButton;
use minicode_ui::button::IconButtonTone;
use minicode_ui::focus;
use minicode_ui::focus::TracksButton;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::locator::{Target, locator};
use minicode_ui::popover::AnchorSlot;
use minicode_ui::row_fill::{ROW_FILL_GROUP, row_fill};
use minicode_ui::text::tabular_nums;
use minicode_ui::tooltip::tooltip;

use crate::jobs::JOBS_ICON;
use crate::window::TitlebarDrag;
use crate::workspace::Workspace;
use crate::workspace::machine_states;

pub(crate) mod projects;
use minicode_app_client::rules::navigator::{
    NavigatorBucket, NavigatorCounts, STATUS_SECTIONS, StatusBucket,
};
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_10, PX_11, PX_12, PX_14, TextStep, TypeScaled};
pub use projects::ProjectsView;

pub const HEADER_HEIGHT: f32 = 40.;
type OpenScreen = fn(&mut Workspace, &mut Window, &mut Context<Workspace>);

pub const TRAFFIC_LIGHTS_WIDTH: f32 = 78.;
const COMPACT_TITLE_NAV_INSET: f32 = 70.;
const PROJECT_SHORTCUTS: &str = "Project shortcuts";
const DEVELOPMENT_BUILD: &str = "Development build";
const HEADER_PAD_RIGHT: f32 = 6.;
const HEADER_ICON: f32 = 14.;
const GROUP_PAD_X: f32 = 8.;
const ROW_HEIGHT: f32 = 32.;
const ROW_PAD_X: f32 = 8.;
const ROW_GAP: f32 = 8.;
const ROW_ICON: f32 = 16.;
const RAIL_ACTION_GAP: f32 = 1.;
const ROW_ICON_OPACITY: f32 = 0.7;
const LABEL_TEXT: TextStep = PX_14;
const LABEL_LEADING: f32 = 1.25;
const SHORTCUT_TEXT: TextStep = PX_11;
const SECTION_TEXT: TextStep = PX_12;
const GLYPH_SLOT: f32 = 16.;
const FOLDER_GLYPH: f32 = 14.;
const BUCKET_DOT: f32 = 6.;
const RESTING_OPACITY: f32 = 0.65;
const DEV_BADGE_FILL: f32 = 0.15;
const DEV_BADGE_TEXT: TextStep = PX_10;
const TRACKING_WIDE_EM: f32 = 0.025;
const SECTION_GAP: f32 = 4.;
const SCOPE_HEIGHT: f32 = 20.;
const SCOPE_MAX_WIDTH: f32 = 160.;
const SCOPE_PAD_X: f32 = 4.;
const SCOPE_GAP: f32 = 4.;
const SCOPE_CHEVRON: f32 = 12.;
const SESSIONS_HEADER_HEIGHT: f32 = 28.;
const SESSIONS_GROUP: &str = "Sessions";
const COMPACT_SESSIONS: &str = "compact-sessions";

pub const ALL_SESSIONS: &str = "All sessions";
pub const COMPACT_WIDTH: f32 = 48.;
pub const PAGE_TITLE_INSET: f32 = TRAFFIC_LIGHTS_WIDTH - COMPACT_WIDTH;
const COMPACT_ACTION: f32 = 32.;
const COMPACT_GAP: f32 = 6.;
const COMPACT_BOTTOM_GAP: f32 = 4.;
const COMPACT_SPACER: f32 = 8.;

pub fn bucket_count(bucket: NavigatorBucket, counts: &NavigatorCounts) -> Option<usize> {
    match bucket {
        NavigatorBucket::Status(status @ (StatusBucket::Needs | StatusBucket::Working)) => {
            Some(counts.get(status)).filter(|count| *count > 0)
        }
        _ => None,
    }
}

pub struct ScopeTrigger<'a> {
    pub label: SharedString,
    pub name: SharedString,
    pub note: Option<SharedString>,
    pub open: bool,
    pub active: bool,
    pub icon: HugeIcon,
    pub anchor: &'a AnchorSlot,
}

pub(crate) fn scope_trigger(
    trigger: ScopeTrigger,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    let id = ElementId::Name("machine-scope".into());
    let handle = focus::tab_stop(id.clone(), window, cx);
    let ring = handle
        .is_focus_visible(window)
        .then(|| focus::ring(RADIUS_DESKTOP.sm, px(0.), theme.accent));
    let locator = locator(
        cx,
        Target::Press,
        Some("machine-scope".into()),
        trigger.name.clone(),
    );
    div()
        .id(id)
        .named(Role::Button, trigger.name.clone())
        .relative()
        .track_button(&handle)
        .flex()
        .flex_none()
        .min_w_0()
        .max_w(px(SCOPE_MAX_WIDTH))
        .h(px(SCOPE_HEIGHT))
        .items_center()
        .gap(px(SCOPE_GAP))
        .px(px(SCOPE_PAD_X))
        .mr(px(-SCOPE_PAD_X))
        .rounded(RADIUS_DESKTOP.sm)
        .text_step(SECTION_TEXT)
        .line_height(px(16.))
        .text_color(theme.text_tertiary)
        .when(trigger.open, |trigger| trigger.bg(theme.fill_hover))
        .when(trigger.active, |trigger| trigger.bg(theme.fill_selected))
        .hover(|style| style.bg(theme.fill_hover).text_color(theme.text))
        .tooltip(tooltip(trigger.name))
        .child(Icon::new(
            trigger.icon,
            px(SCOPE_CHEVRON),
            if trigger.active {
                theme.accent
            } else {
                theme.text_tertiary
            },
        ))
        .child(trigger.anchor.probe())
        .when_some(trigger.note, |button, _| {
            button.child(machine_states::note_dot("machine-scope-note".into(), theme))
        })
        .on_click(cx.listener(|workspace, _, window, cx| workspace.toggle_scope_menu(window, cx)))
        .on_key_down(
            cx.listener(|workspace, event: &gpui::KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    workspace.toggle_scope_menu(window, cx);
                }
            }),
        )
        .children(ring)
        .children(locator)
}

struct Action {
    id: &'static str,
    label: &'static str,
    icon: HugeIcon,
    shortcut: Option<String>,
    active: bool,
    destination: bool,
}

fn action_row(
    action: Action,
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
    let name = match &action.shortcut {
        Some(shortcut) => format!("{} ({shortcut})", action.label),
        None => action.label.to_owned(),
    };
    let name = SharedString::from(name);
    let locator = locator(cx, Target::Press, Some(action.id.into()), name.clone());
    div()
        .id(id)
        .named(Role::Button, name)
        .group(action.id)
        .relative()
        .track_button(&handle)
        .flex()
        .items_center()
        .gap(px(ROW_GAP))
        .h(px(ROW_HEIGHT))
        .px(px(ROW_PAD_X))
        .rounded(RADIUS_DESKTOP.sm)
        .text_color(ink)
        .child(
            row_fill()
                .rounded(RADIUS_DESKTOP.sm)
                .when(action.active, |fill| fill.bg(theme.fill_selected))
                .when(!action.active, |fill| {
                    fill.group_hover(action.id, |style| style.bg(theme.fill_control))
                }),
        )
        .when(!action.active, |row| {
            row.hover(|style| style.text_color(theme.text))
        })
        .when(action.destination, |row| row.aria_selected(action.active))
        .when(shown, |row| row.cursor_default())
        .child(div().opacity(ROW_ICON_OPACITY).child(
            Icon::new(action.icon, px(ROW_ICON), ink).group_hover_color(action.id, theme.text),
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_step(LABEL_TEXT)
                .line_height(relative(LABEL_LEADING))
                .font_weight(FontWeight::MEDIUM)
                .child(action.label),
        )
        .children(action.shortcut.map(|shortcut| {
            div()
                .flex_none()
                .text_step(SHORTCUT_TEXT)
                .text_color(theme.text_faint)
                .child(shortcut)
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

fn bucket_glyph(bucket: NavigatorBucket, theme: &Theme) -> AnyElement {
    let dot = div().size(px(BUCKET_DOT)).rounded_full();
    match bucket {
        NavigatorBucket::All => {
            Icon::new(HugeIcon::Folder, px(FOLDER_GLYPH), theme.text).into_any_element()
        }
        NavigatorBucket::Status(StatusBucket::Needs) => dot.bg(theme.needs).into_any_element(),
        NavigatorBucket::Status(StatusBucket::Working) => dot.bg(theme.working).into_any_element(),
        NavigatorBucket::Status(StatusBucket::Idle) => dot
            .border_1()
            .border_color(theme.stroke_strong)
            .into_any_element(),
    }
}

fn bucket_row(
    bucket: NavigatorBucket,
    title: &'static str,
    selected: bool,
    count: Option<usize>,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    let key: SharedString = format!("bucket-{title}").into();
    let id = ElementId::Name(key.clone());
    let handle = focus::tab_stop(id.clone(), window, cx);
    let ring = handle
        .is_focus_visible(window)
        .then(|| focus::ring(RADIUS_DESKTOP.sm, px(0.), theme.accent));
    let name: SharedString = match count {
        Some(count) => format!("{title} {count}").into(),
        None => title.into(),
    };
    let locator = locator(cx, Target::Press, Some(key), name.clone());
    div()
        .id(id)
        .named(Role::Button, name)
        .relative()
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
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(GLYPH_SLOT))
                .when(!selected, |slot| slot.opacity(RESTING_OPACITY))
                .child(bucket_glyph(bucket, theme)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .when(!selected, |label| label.opacity(RESTING_OPACITY))
                .text_step(LABEL_TEXT)
                .line_height(relative(LABEL_LEADING))
                .font_weight(FontWeight::MEDIUM)
                .child(title),
        )
        .children(count.map(|count| {
            div()
                .flex_none()
                .text_step(SHORTCUT_TEXT)
                .font_features(tabular_nums())
                .text_color(theme.text_tertiary)
                .child(SharedString::from(count.to_string()))
        }))
        .on_click(
            cx.listener(move |workspace, _, window, cx| workspace.pick_bucket(bucket, window, cx)),
        )
        .on_key_down(
            cx.listener(move |workspace, event: &gpui::KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    workspace.pick_bucket(bucket, window, cx);
                }
            }),
        )
        .children(ring)
        .children(locator)
}

pub(crate) fn bound_chord(command: &str, cx: &gpui::App) -> Option<String> {
    cx.try_global::<crate::settings::runtime::SettingsRuntime>()
        .and_then(|runtime| runtime.shortcuts.chord(command))
        .map(crate::shortcuts::shortcut_label)
}

pub(crate) fn dev_badge(theme: &Theme) -> impl IntoElement + use<> {
    div()
        .id("dev-badge")
        .tooltip(minicode_ui::tooltip::tooltip(DEVELOPMENT_BUILD))
        .mr(px(4.))
        .flex_none()
        .px(px(6.))
        .py(px(2.))
        .rounded(RADIUS_DESKTOP.sm)
        .bg(theme.skill.opacity(DEV_BADGE_FILL))
        .text_step(DEV_BADGE_TEXT)
        .line_height(relative(1.5))
        .font_weight(FontWeight::MEDIUM)
        .letter_spacing(px(DEV_BADGE_TEXT.size() * TRACKING_WIDE_EM))
        .text_color(theme.skill)
        .child("Dev")
}

pub struct NavState<'a> {
    pub width: f32,
    pub order: &'a NavOrder,
    pub projects: Option<ProjectsView>,
    pub can_back: bool,
    pub can_forward: bool,
    pub new_open: bool,
    pub notes_open: bool,
    pub automations_open: bool,
    pub jobs_open: bool,
    pub selected: NavigatorBucket,
    pub counts: &'a NavigatorCounts,
    pub new_anchor: &'a AnchorSlot,
    pub scope: Option<ScopeTrigger<'a>>,
    pub inbox_open: bool,
    pub inbox_unseen: bool,
    pub automations_dot: Option<AutomationIssueKind>,
    pub sessions: Option<AnyElement>,
    pub narrow: Vec<AnyElement>,
}

pub struct RailActions<'a> {
    pub order: &'a NavOrder,
    pub new_open: bool,
    pub notes_open: bool,
    pub automations_open: bool,
    pub jobs_open: bool,
    pub new_anchor: &'a AnchorSlot,
    pub inbox_open: bool,
    pub inbox_unseen: bool,
    pub automations_dot: Option<AutomationIssueKind>,
}

pub struct RailSessions {
    pub title: Option<SharedString>,
    pub failures: Vec<AnyElement>,
    pub list: AnyElement,
}

pub fn nav_rail(
    state: NavState,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    let NavState {
        width,
        order,
        projects,
        can_back,
        can_forward,
        new_open,
        notes_open,
        automations_open,
        jobs_open,
        selected,
        counts,
        new_anchor,
        scope,
        inbox_open,
        inbox_unseen,
        automations_dot,
        sessions,
        narrow,
    } = state;
    let scope = scope.map(|scope| scope_trigger(scope, theme, window, cx));
    let panel = cx.listener(|workspace, _, _, cx| workspace.toggle_project_rail(cx));
    let header = div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(HEADER_HEIGHT))
        .pr(px(HEADER_PAD_RIGHT))
        .titlebar_drag()
        .child(div().flex_none().w(px(TRAFFIC_LIGHTS_WIDTH)))
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .justify_end()
                .when(cfg!(debug_assertions), |slot| slot.child(dev_badge(theme))),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .outside_titlebar_drag()
                .children(visit_buttons(can_back, can_forward, cx))
                .child(
                    IconButton::new(
                        "toggle-projects",
                        HugeIcon::PanelLeft,
                        px(HEADER_ICON),
                        "Toggle Projects",
                    )
                    .tone(IconButtonTone::Active)
                    .on_click(move |event, window, cx| panel(event, window, cx)),
                ),
        );
    let actions = sessions.is_none().then(|| {
        rail_actions(
            RailActions {
                order,
                new_open,
                notes_open,
                automations_open,
                jobs_open,
                new_anchor,
                inbox_open,
                inbox_unseen,
                automations_dot,
            },
            theme,
            window,
            cx,
        )
    });
    let mut buckets = Vec::new();
    let every = [(NavigatorBucket::All, ALL_SESSIONS)].into_iter().chain(
        STATUS_SECTIONS
            .iter()
            .map(|status| (NavigatorBucket::Status(*status), status.title())),
    );
    for (bucket, title) in every {
        buckets.push(bucket_row(
            bucket,
            title,
            bucket == selected && !inbox_open && !notes_open && !automations_open && !jobs_open,
            bucket_count(bucket, counts),
            theme,
            window,
            cx,
        ));
    }
    let settings = action_row(
        Action {
            id: "rail-settings",
            label: "Settings",
            icon: HugeIcon::Settings,
            shortcut: bound_chord("App: Settings", cx),
            active: false,
            destination: false,
        },
        |workspace, window, cx| workspace.open_settings(window, cx),
        theme,
        window,
        cx,
    );
    let hidden_work = crate::notice::cards::background::hidden_work(false, window, cx);
    let update_notice = Workspace::render_backend_update_notice(theme, window, cx);
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(width))
        .h_full()
        .border_r_1()
        .border_color(theme.stroke_separator)
        .child(header)
        .children(actions)
        .child(match (sessions, projects) {
            (Some(list), _) => list,
            (None, Some(view)) => projects::project_sections(
                view,
                Some(header_accessory(scope, narrow)),
                theme,
                window,
                cx,
            )
            .into_any_element(),
            (None, None) => div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .pb(px(8.))
                .child(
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
                                .child(SharedString::from("Sessions")),
                        )
                        .child(header_accessory(scope, narrow)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .px(px(GROUP_PAD_X))
                        .mb(px(8.))
                        .children(buckets),
                )
                .into_any_element(),
        })
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(1.))
                .p(px(8.))
                .child(hidden_work)
                .children(update_notice)
                .child(settings),
        )
}

pub fn rail_actions(
    actions: RailActions,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Div {
    let RailActions {
        order,
        new_open,
        notes_open,
        automations_open,
        jobs_open,
        new_anchor,
        inbox_open,
        inbox_unseen,
        automations_dot,
    } = actions;
    let shown = order.shown(false, cx);
    let mut rows = Vec::with_capacity(shown.len());
    for &action in &shown {
        let (id, label, icon, shortcut, active, open): (
            &'static str,
            &'static str,
            HugeIcon,
            Option<&'static str>,
            bool,
            OpenScreen,
        ) = match action {
            NavAction::New => (
                "rail-new",
                "New",
                HugeIcon::Plus,
                None,
                new_open,
                |workspace, window, cx| workspace.toggle_new_menu(window, cx),
            ),
            NavAction::Search => (
                "rail-search",
                "Search",
                HugeIcon::Search,
                Some("App: Search"),
                false,
                |workspace, window, cx| workspace.toggle_search(window, cx),
            ),
            NavAction::Jobs => (
                "rail-jobs",
                "Jobs",
                JOBS_ICON,
                None,
                jobs_open,
                |workspace, window, cx| workspace.open_jobs(window, cx),
            ),
            NavAction::Inbox => (
                "rail-inbox",
                "Inbox",
                HugeIcon::Inbox,
                None,
                inbox_open,
                |workspace, window, cx| workspace.open_inbox(window, cx),
            ),
            NavAction::Notes => (
                "rail-notes",
                "Notes",
                HugeIcon::File,
                None,
                notes_open,
                |workspace, window, cx| workspace.open_notes(window, cx),
            ),
            NavAction::Automations => (
                "rail-automations",
                "Automations",
                minicode_ui::icon::AUTOMATION_ICON,
                None,
                automations_open,
                |workspace, window, cx| workspace.open_automations(None, window, cx),
            ),
            NavAction::Sessions => continue,
        };
        let row = action_row(
            Action {
                id,
                label,
                icon,
                shortcut: shortcut.and_then(|command| bound_chord(command, cx)),
                active,
                destination: !matches!(action, NavAction::New | NavAction::Search),
            },
            open,
            theme,
            window,
            cx,
        );
        let row = match action {
            NavAction::New => row.child(new_anchor.probe()),
            NavAction::Inbox => {
                crate::workspace::inbox_menu::inbox_row(row, inbox_unseen, false, theme, cx)
            }
            NavAction::Automations => {
                crate::workspace::inbox_menu::automations_row(row, automations_dot, false, theme)
            }
            NavAction::Search | NavAction::Jobs | NavAction::Notes | NavAction::Sessions => row,
        };
        rows.push(order.row(action, &shown, RAIL_ACTION_GAP, row, window, cx));
    }
    order.track(
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(RAIL_ACTION_GAP))
            .px(px(GROUP_PAD_X))
            .pt(px(2.))
            .pb(px(8.))
            .children(rows),
        cx,
    )
}

fn header_accessory(scope: Option<impl IntoElement>, narrow: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(SECTION_GAP))
        .children(scope)
        .children(narrow)
        .into_any_element()
}

pub fn sessions_header(
    title: Option<SharedString>,
    scope: Option<AnyElement>,
    narrow: Vec<AnyElement>,
    theme: &Theme,
) -> Div {
    div()
        .debug_selector(|| "rail-sessions-header".to_owned())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(SECTION_GAP))
        .h(px(SESSIONS_HEADER_HEIGHT))
        .pl(px(12.))
        .pr(px(GROUP_PAD_X))
        .children(title.map(|title| {
            div()
                .flex_none()
                .px(px(4.))
                .text_step(SECTION_TEXT)
                .line_height(px(16.))
                .text_color(theme.text_tertiary)
                .child(title)
        }))
        .children(scope)
        .child(div().flex_1())
        .children(narrow)
}

pub fn session_group(title: Option<SharedString>) -> Stateful<Div> {
    div()
        .id("rail-sessions")
        .named(Role::Group, title.unwrap_or(SESSIONS_GROUP.into()))
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
}

pub fn rail_sessions(
    sessions: RailSessions,
    scope: Option<AnyElement>,
    narrow: Vec<AnyElement>,
    theme: &Theme,
) -> impl IntoElement + use<> {
    let RailSessions {
        title,
        failures,
        list,
    } = sessions;
    session_group(title.clone())
        .child(sessions_header(title, scope, narrow, theme))
        .children(failures)
        .child(list)
}

pub fn visit_buttons(
    can_back: bool,
    can_forward: bool,
    cx: &mut Context<Workspace>,
) -> [IconButton; 2] {
    visit_buttons_for(Some(cx.weak_entity()), can_back, can_forward, cx)
}

pub fn visit_buttons_for(
    workspace: Option<gpui::WeakEntity<Workspace>>,
    can_back: bool,
    can_forward: bool,
    cx: &gpui::App,
) -> [IconButton; 2] {
    let back = workspace.clone();
    let back_name = crate::shortcuts::with_shortcut("Back", "Tab: Back", cx);
    let forward_name = crate::shortcuts::with_shortcut("Forward", "Tab: Forward", cx);
    [
        IconButton::new("back", HugeIcon::ChevronLeft, px(HEADER_ICON), back_name)
            .disabled(!can_back)
            .disabled_focusable(true)
            .on_click(move |_, window, cx| {
                if let Some(workspace) = &back {
                    let _ = workspace.update(cx, |workspace, cx| workspace.rail_back(window, cx));
                }
            }),
        IconButton::new(
            "forward",
            HugeIcon::ChevronRight,
            px(HEADER_ICON),
            forward_name,
        )
        .disabled(!can_forward)
        .disabled_focusable(true)
        .on_click(move |_, window, cx| {
            if let Some(workspace) = &workspace {
                let _ = workspace.update(cx, |workspace, cx| workspace.rail_forward(window, cx));
            }
        }),
    ]
}

pub fn compact_title_nav(
    can_back: bool,
    can_forward: bool,
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    div()
        .debug_selector(|| "compact-title-nav".into())
        .flex()
        .flex_none()
        .items_center()
        .pl(px(COMPACT_TITLE_NAV_INSET))
        .children(visit_buttons(can_back, can_forward, cx))
}

pub fn visit_header(
    can_back: bool,
    can_forward: bool,
    theme: &Theme,
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(HEADER_HEIGHT))
        .pr(px(HEADER_PAD_RIGHT))
        .border_b_1()
        .border_color(theme.stroke_separator)
        .titlebar_drag()
        .child(div().flex_none().w(px(TRAFFIC_LIGHTS_WIDTH)))
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .justify_end()
                .when(cfg!(debug_assertions), |slot| slot.child(dev_badge(theme))),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .outside_titlebar_drag()
                .children(visit_buttons(can_back, can_forward, cx)),
        )
}

mod compact;
mod order;
pub use compact::{CompactState, compact_rail};
pub use order::{NavAction, NavOrder};
