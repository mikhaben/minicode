mod connection;
pub mod decks;
pub mod drag;
mod events;
mod filesystem;
pub mod layout;
pub mod menu_bar;
mod navigator;
mod panes;
pub mod preflight;
pub mod project_rail;
mod reservations;
mod seen;
mod session_fallback;
mod session_lifecycle;
mod startup;
use session_lifecycle::DraftTab;
pub mod snapshot;
pub mod tabs;
mod view;
mod window_state;
mod window_title;

use std::collections::{HashMap, HashSet};
mod agent_memo;
mod artifact_tabs;
mod automation_confirm;
mod automations;
mod cached_parts;
mod capture;
mod composer_bar;
mod delivery;
mod diff_stats;
mod editor_drive;
mod empty_quote;
mod escape_stop;
pub mod folders;
pub mod held_creates;
pub mod inbox_ask;
pub mod inbox_links;
pub mod inbox_menu;
pub mod inbox_surface;
mod jobs;
mod key_dispatch;
pub mod linked_panels;
pub mod linked_updates;
mod list_follow;
mod load_failures;
pub mod local_lists;
mod machine_badge;
pub mod machine_states;
pub mod narrow;
#[path = "notes/workspace.rs"]
mod notes;
#[path = "notices/workspace.rs"]
mod notices;
pub mod open_agent;
mod operator_watches;
mod overview_panel;
mod palette;
mod presentation;
mod project_identity;
mod project_open;
mod projectless_picker;
pub mod quick_composer;
mod rail_chrome;
#[cfg(test)]
mod rail_scroll_tests;
mod remote_lists;
mod remote_snapshots;
mod restored_remote;
mod session_changes_tabs;
pub mod session_menu;
mod settings;
mod side_panel;
#[cfg(test)]
mod side_panel_tests;
mod subagent_tabs;
mod tab_close;
mod toolbar_plugins;
#[cfg(test)]
mod undo_window_status_tests;
mod usage;
#[cfg(test)]
mod usage_limit_rail_tests;
#[cfg(test)]
mod work_hold_tests;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::{
    AnyElement, AnyView, AppContext, Context, Entity, FocusHandle, Focusable, FontWeight,
    IntoElement, Pixels, Point, Render, Role, SharedString, Subscription, Task, Window, div, list,
    prelude::*, px,
};
use minicode_app_client::rules::appearance::HexColor;
use minicode_app_client::rules::held_ticker::HeldTicker;
use minicode_app_client::rules::machine_status::{
    BannerAction, BannerContext, BannerTone, Clock as StatusClock, ConnectionGrace,
    ConnectionState, LinkState, shown_daemon_state,
};
use minicode_app_client::rules::navigator::{NavigatorBucket, NavigatorCounts, StatusBucket};
use minicode_app_client::rules::session_list::is_session_busy;
use minicode_app_client::rules::skills::has_native_commands;
use minicode_connection::link::{CommandError, MachineStatus};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::automations::{RemindersList, RemindersListParams};
use minicode_connection::minicode_protocol::backend::NoParams;
use minicode_connection::minicode_protocol::backend::{ClientDocumentGet, ClientDocumentKey};
use minicode_connection::minicode_protocol::git::{GitCommit, GitDiffIndex};
use minicode_connection::minicode_protocol::history::{
    FoldersDelete, FoldersDeleteParams, FoldersState, FoldersTopic, FoldersTopicParams,
    FoldersUpsert, FoldersUpsertParams, SessionFolder,
};
use minicode_connection::minicode_protocol::organization::{PinsTopic, PinsTopicParams};
use minicode_connection::minicode_protocol::remote::{
    Machine as RemoteMachine, MachineConnection, MachinesTopic,
};
use minicode_connection::minicode_protocol::sessions::{
    HostProject, HostSessionSummary, ProjectsAdd, ProjectsOpenParams, ProjectsTopic,
    ProjectsTopicParams, SessionStatus, SessionsListParams, SessionsListTopic,
};
use minicode_connection::minicode_protocol::{Method, Topic};
use minicode_launch::Screenshot;
use minicode_theme::{DEFAULT_APPEARANCE, RADIUS_DESKTOP, derive_theme};
use minicode_ui::clock::ExecutorClock;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::menu::{self, ActionMenu, MenuEntry, MenuItem};
use minicode_ui::notice::{NoticeRow, NoticeShell, NoticeTone};
use minicode_ui::popover::{Align, Anchor, AnchorSlot};
use minicode_ui::{Field, FieldColors, FieldEvent, FieldKind, RowList};
use minicode_ui::{field, screenshot, theme};

use crate::composer::Composer;
use crate::device::{self, DeviceSettings};
use crate::drafts::{DraftCache, DraftKey};
use crate::drive::{self, Action, Workload};
use crate::files::editor_pane::{EditorPane, EditorPaneEvent};
use crate::files::preview::ImageFile;
use crate::files::tree::{self as file_tree, FileTree, TreeEvent};
#[cfg(test)]
use crate::listing::live_priorities;
use crate::listing::{Clock, Priorities, View};
use crate::machine::Machine;
use crate::nav;
use crate::new_session::{NewSession, NewSessionEvent};
use crate::notice::{self, NoticeState, View as NoticeView};
use crate::overlays::Overlays;
use crate::project_picker::PickerProject;
use crate::rail::{self, Item, RailItem, RailKey, Sidebar};
use crate::remote_project::{Picked, RemoteProjectDialog, Target};
use crate::restore::{WORKSPACE_DOCUMENT_KEY, restored_session};
use crate::scope::{MachineScope, Scope, host_path, raw_folder, unscoped};
use crate::session_view::{SessionEvent, SessionView};
use crate::sessions::{Feed, ProjectLook, ProjectRef, SessionList, Source};
use crate::settings::appearance::Preferences;
use crate::shortcuts::Invoke;
use crate::source_control::actions::Rewritten;
use crate::source_control::changes::{ChangesEvent, ChangesPanel};
use crate::source_control::commit_diff::{CommitDiff, CommitDiffEvent};
use crate::source_control::history::{HistoryEvent, HistoryGraph};
use crate::source_control::index_changes::changed_file_paths;
use crate::source_control::working_tree_diff::{WorkingDiffEvent, WorkingTreeDiff};
use crate::swatches;
use crate::terminal::dock::{Project as TerminalProject, Terminals, TerminalsEvent};
use crate::transcript::AgentSender;
use decks::{Closed, Decks};
use minicode_app_client::rules::file_preview::is_image_path;
use minicode_app_client::rules::git_rules::working_tree::DiffSide;
use minicode_app_client::rules::paths::{path_key, resolve_workspace_path};
use minicode_app_client::rules::terminal_tabs::{TerminalCwdSession, new_terminal_cwd};
use minicode_app_client::rules::workspace_tabs::DockSide;
use minicode_app_client::rules::workspace_tabs::{
    ChangeKind, CommitTabSource, FilePaneTab, LoadedSession, TabSession, files_in_workspace_tabs,
    is_changes_tab, is_commit_tab, new_changes_tab, new_commit_tab, new_file_tab,
    releasable_session_ids, same_project_path,
};
use minicode_app_client::rules::workspace_tabs::{focused_file_tab, is_filesystem_tab};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_ui::a11y::Named;
use minicode_ui::code_block::CodePath;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::tabs::{TabLook, TabStrip};
use minicode_ui::type_scale::{PX_11, PX_12, TextStep, TypeScaled};
use tabs as title_tabs;

#[derive(Debug, PartialEq, Eq)]
enum Restore {
    Waiting,
    Saved,
    Session(Option<String>),
    Failed(String),
    Applied,
}

const HOME_DRAFT_CWD: &str = "~";

pub fn restore_failure(message: &str) -> String {
    format!("Could not restore workspace: {message}")
}

const RAIL_OVERDRAW: Pixels = px(200.);
const OPEN_PROJECTS: &str = "Open projects";
const BOOT_HEADER: f32 = 40.;
const BOOT_PROJECTS: f32 = 200.;
const BOOT_SESSIONS: f32 = 260.;
const BOOT_FOOTER: f32 = 28.;
const NEW_MENU_WIDTH: Pixels = px(230.);
const FOLDER_MENU_WIDTH: Pixels = px(260.);
const SCOPE_MENU_WIDTH: Pixels = px(320.);
const TAB_MENU_WIDTH: Pixels = px(260.);
const ALL_MACHINES: &str = "All machines";
const SCOPE_HEADING: &str = "Show projects on";
const STATUS_TEXT: TextStep = PX_12;
const TIME_REFRESH: Duration = Duration::from_secs(30);
const LOCAL_MACHINE: &str = "local";
const NOTICE_TEXT: TextStep = PX_11;
const NOTICE_ICON: f32 = 16.;
const NOTICE_CHECK: f32 = 14.;
const NOTICE_CHECK_GAP: f32 = 4.;
const NOTICE_BUTTON_X: f32 = 8.;
const NOTICE_BUTTON_Y: f32 = 4.;
const NOTICE_WORD_WIDTH: f32 = 150.;
const BUSY_OPACITY: f32 = 0.6;

#[derive(Clone)]
enum Menu {
    New {
        keyboard: bool,
    },
    Scope {
        keyboard: bool,
    },
    Folder {
        place: String,
        folder_id: String,
        at: Point<Pixels>,
    },
}

enum FolderWrite {
    Upsert(SessionFolder),
    Delete {
        project_id: String,
        folder_id: String,
    },
}

pub struct Renaming {
    pub place: String,
    pub folder_id: String,
    pub field: Entity<Field>,
    _events: Subscription,
    _blur: Subscription,
}

fn link_state(status: &MachineStatus) -> LinkState {
    match status {
        MachineStatus::Connecting => LinkState::Connecting,
        MachineStatus::Open { .. } => LinkState::Open,
        MachineStatus::Reconnecting {
            attempt, message, ..
        } => LinkState::Reconnecting {
            attempt: *attempt,
            message: message.clone(),
        },
        MachineStatus::Failed { reason, message } => LinkState::Failed {
            reason: reason.clone(),
            message: message.clone(),
        },
    }
}

struct Tree {
    env: Option<String>,
    view: Entity<FileTree>,
    _events: Subscription,
}

struct Changes {
    env: Option<String>,
    cwd: String,
    harness: HarnessId,
    view: Entity<ChangesPanel>,
    graph: Entity<HistoryGraph>,
    index: Option<GitDiffIndex>,
    _events: Subscription,
    _graph: Subscription,
    _index: Subscription,
}

enum Review {
    Working {
        diff: Entity<WorkingTreeDiff>,
        focus: (Option<String>, Option<DiffSide>),
        _events: Subscription,
    },
    Commit {
        diff: Entity<CommitDiff>,
        _events: Subscription,
    },
}

impl Review {
    fn view(&self) -> AnyView {
        match self {
            Review::Working { diff, .. } => diff.clone().into(),
            Review::Commit { diff, .. } => diff.clone().into(),
        }
    }
}

struct Remote {
    machine: Machine,
    _projects: Option<Task<()>>,
}

pub struct Workspace {
    glass: bool,
    drafts: DraftCache,
    machine: Option<Machine>,
    shown_connection: ConnectionState,
    connection_clock: ExecutorClock,
    grace: Option<ConnectionGrace>,
    grace_wake: Option<(i64, Task<()>)>,
    notice: NoticeState,
    notice_tick: Option<Task<()>>,
    cards: notices::Cards,
    environment_id: Option<String>,
    sessions: SessionList,
    agent_memo: std::cell::RefCell<agent_memo::AgentMemo>,
    rail: RowList<RailKey>,
    parts: cached_parts::CachedParts,
    rail_items: Vec<RailItem>,
    rail_sections: HashMap<String, rail::SectionKind>,
    machine_presentation: machine_badge::MachinePresentation,
    dragging: drag::Dragging,
    project_drag: project_rail::drag::RailDrag,
    rail_chrome_height: std::rc::Rc<std::cell::Cell<gpui::Pixels>>,
    folded: HashSet<String>,
    bucket: NavigatorBucket,
    counts: NavigatorCounts,
    menu: Option<Menu>,
    renaming: Option<Renaming>,
    pressed_working: Option<minicode_app_client::rules::session_list::WorkingKeys>,
    new_anchor: AnchorSlot,
    scope_anchor: AnchorSlot,
    settings: DeviceSettings,
    machine_rows: Vec<RemoteMachine>,
    machine_states: machine_states::MachineStates,
    remote_snapshots: remote_snapshots::RemoteSnapshots,
    remote_lists: remote_lists::RemoteLists,
    offline_views: HashSet<String>,
    local_name: Option<String>,
    remote_project: Option<(Entity<RemoteProjectDialog>, Subscription)>,
    key_dispatch: key_dispatch::KeyDispatch,
    problems: Vec<String>,
    load_failures: load_failures::LoadFailures,
    narrow: narrow::Narrow,
    layout: layout::Layout,
    menu_bar: menu_bar::MenuBar,
    focus: FocusHandle,
    window_hooks: Vec<Subscription>,
    projects: project_rail::ProjectRail,
    projects_ui: project_rail::RailState,
    picks: session_menu::Picks,
    restore_update: Entity<crate::restore_update::RestoreUpdate>,
    open: Option<Entity<SessionView>>,
    seen_focus: minicode_app_client::rules::session_seen::SeenFocus,
    overview: Entity<crate::overview::SessionOverview>,
    history: Entity<crate::session_view::TurnHistory>,
    pane_room: crate::overview::side_panel::PaneRoom,
    views: HashMap<String, (Entity<SessionView>, Subscription)>,
    cleared_limit_runs: HashMap<String, String>,
    live_limits: HashMap<String, crate::listing::LiveLimit>,
    delivery_sending: HashSet<String>,
    decks: Decks,
    saved_tabs: HashMap<String, title_tabs::SavedTab>,
    pending_stubs: Vec<minicode_app_client::rules::workspace_tabs::WorkspaceSessionStub>,
    relist_due: bool,
    project_return: minicode_app_client::rules::workspace_tabs::ProjectReturnMemory,
    reservations: reservations::Reservations,
    sidebar: Sidebar,
    sidebar_in_rail: bool,
    tree: Option<Tree>,
    changes: Option<Changes>,
    diff_stats: diff_stats::DiffStats,
    tab_menu: Option<(String, Point<Pixels>)>,
    toolbar: toolbar_plugins::Toolbar,
    escape_held: bool,
    overlays: Entity<Overlays>,
    settings_view: Option<Entity<crate::settings::view::SettingsView>>,
    inbox: Option<(Entity<crate::inbox::Inbox>, Subscription)>,
    inbox_state: Option<Entity<crate::inbox::state::InboxState>>,
    remote_inbox_states: HashMap<String, Entity<crate::inbox::state::InboxState>>,
    link_dialog: Option<inbox_links::LinkDialogSurface>,
    linked_panels: Vec<linked_panels::LinkedPanelSurface>,
    inbox_observer: Option<Subscription>,
    inbox_menu: inbox_menu::InboxMenu,
    linked: linked_updates::LinkedActivity,
    project_activity: project_rail::ProjectActivity,
    inbox_asks: HashMap<String, inbox_ask::InboxAsk>,
    ask_panel: Option<Subscription>,
    automations: Option<automations::AutomationsSurface>,
    jobs: Option<jobs::JobsSurface>,
    pending_reveal: Option<Subscription>,
    window_title: String,
    held_creates: HashMap<String, held_creates::Held>,
    usage_footer: Entity<crate::usage_footer::UsageFooter>,
    notes: crate::notes::Host,
    capture: Option<Screenshot>,
    staged: Option<capture::Staged>,
    capture_surface: Option<AnyView>,
    drive: Option<Workload>,
    restore: Restore,
    drive_started: Option<Instant>,
    _driving: Option<Task<()>>,
    _machine_status: Option<Subscription>,
    _fallback_catalog: Subscription,
    _preflight: Option<Subscription>,
    _preferences: Option<Subscription>,
    terminals: Entity<Terminals>,
    previews: HashMap<String, Entity<ImageFile>>,
    subagent_tabs: subagent_tabs::SubagentTabs,
    session_changes_tabs: session_changes_tabs::SessionChangesTabs,
    artifact_tabs: artifact_tabs::ArtifactTabs,
    editors: HashMap<String, (Entity<EditorPane>, Subscription)>,
    reviews: HashMap<String, Review>,
    new_sessions: HashMap<String, (Entity<NewSession>, Subscription)>,
    _terminal_events: Subscription,
    _loading: Vec<Task<()>>,
    project_feeds: HashMap<String, Vec<Task<()>>>,
    operator_watches: HashMap<String, minicode_connection::leases::Lease>,
    operator_watch_observer: Option<Subscription>,
    automations_state: automations::AutomationState,
    remotes: HashMap<String, Remote>,
    clock: Rc<Clock>,
    held: Option<HeldTicker<Priorities>>,
    work_holds: minicode_app_client::rules::work_hold::WorkHolds,
    working: minicode_app_client::rules::session_list::WorkingKeys,
    rail_motion: minicode_ui::reorder::ReorderMotion,
    hold_wake: Option<(i64, Task<()>)>,
    _time_refresh: Task<()>,
}

fn shown_scope(picked: &str, local: Option<&str>, rows: &[RemoteMachine]) -> MachineScope {
    if picked.is_empty() || rows.is_empty() {
        MachineScope::All
    } else if Some(picked) == local {
        MachineScope::One(None)
    } else if rows.iter().any(|row| row.environment_id == picked) {
        MachineScope::One(Some(picked.to_owned()))
    } else {
        MachineScope::All
    }
}

fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

fn capture_failed(problem: &str) -> ! {
    eprintln!("screenshot: {problem}");
    std::process::exit(1);
}

impl Workspace {
    pub(super) fn invoke(&mut self, action: &Invoke, window: &mut Window, cx: &mut Context<Self>) {
        match action.command.as_str() {
            "Terminal: New" | "Terminal: New Tab" => self.open_terminal(None, window, cx),
            "Terminal: Toggle Dock" => self.toggle_terminals(window, cx),
            "Search: All" => self.open_palette(crate::palette::Mode::All, window, cx),
            "Search: Files" => self.open_palette(crate::palette::Mode::Files, window, cx),
            "App: Toggle Sidebar" => self.toggle_project_rail(cx),
            "App: Toggle Session Sidebar" => self.toggle_session_sidebar(cx),
            "App: New Window" => cx.defer(crate::window::open_new_window),
            "App: Switch Recent Model" => self.switch_model(window, cx),
            "App: Choose Model" => self.choose_model(window, cx),
            crate::shortcuts::FOCUS_CHAT_COMMAND => self.focus_chat(window, cx),
            "Composer: Toggle Workspace" => self.toggle_draft_workspace(window, cx),
            "Session: Fork" => self.fork_active_session(window, cx),
            "View: Reload" => {
                let dirty = self.has_unsaved_files(cx);
                window.defer(cx, move |window, cx| {
                    crate::window::ask_to_reload(dirty, window, cx)
                });
            }
            crate::app_menu::INBOX => self.open_inbox(window, cx),
            crate::app_menu::NOTES => self.open_notes(window, cx),
            crate::app_menu::SIDEBAR_APPEARANCE => {
                self.open_settings_page("appearance", window, cx)
            }
            _ => self.settings_shortcut(action, window, cx),
        }
    }
}

fn subject(source: Source, project_id: &str) -> String {
    if project_id.is_empty() {
        source.topic().to_owned()
    } else {
        format!("{} {project_id}", source.topic())
    }
}

fn unexpected_step<T: minicode_connection::minicode_protocol::Topic>(
    source: Source,
    project_id: &str,
    step: Result<Step<T>, String>,
) -> String {
    let subject = subject(source, project_id);
    match step {
        Ok(Step::End { reason, .. }) => format!("{subject} ended: {reason:?}"),
        Ok(Step::Bytes { .. } | Step::Replay { .. }) => format!("{subject} sent terminal bytes"),
        Ok(Step::Snapshot { .. } | Step::Event { .. }) => {
            format!("{subject} sent a step this app does not place")
        }
        Err(problem) => format!("{subject}: {problem}"),
    }
}

fn drive_failed(problem: &str) -> ! {
    eprintln!("drive: {problem}");
    std::process::exit(1);
}

fn notice_button(
    id: SharedString,
    aria: SharedString,
    label: SharedString,
    theme: &minicode_theme::Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let hover = theme.fill_strong;
    let selector = id.clone();
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .named(Role::Button, aria)
        .flex_none()
        .px(px(NOTICE_BUTTON_X))
        .py(px(NOTICE_BUTTON_Y))
        .rounded(RADIUS_DESKTOP.sm)
        .bg(theme.fill_control)
        .text_step(NOTICE_TEXT)
        .font_weight(FontWeight::MEDIUM)
        .hover(move |style| style.bg(hover))
        .cursor_pointer()
        .reachable(minicode_outline(theme))
        .on_click(on_click)
        .child(label)
}

fn machine_icon(theme: &minicode_theme::Theme) -> Icon {
    Icon::new(HugeIcon::Laptop, px(NOTICE_ICON), theme.text_tertiary)
}

fn machine_row(
    row: notice::Row,
    icon: AnyElement,
    theme: &minicode_theme::Theme,
    on_action: impl Fn(BannerAction, &mut Window, &mut gpui::App) + 'static,
) -> NoticeRow {
    let name = row.name.clone();
    let mut item = NoticeRow::new(
        SharedString::from(format!("machine-{}", row.machine)),
        icon,
        row.name,
    );
    if let Some(detail) = row.detail {
        item = item.below(
            div()
                .text_step(NOTICE_TEXT)
                .text_color(theme.text_tertiary)
                .child(capitalized(&detail)),
        );
    }
    if let Some(progress) = row.busy {
        return item.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .px(px(NOTICE_BUTTON_X))
                .py(px(NOTICE_BUTTON_Y))
                .rounded(RADIUS_DESKTOP.sm)
                .bg(theme.fill_control)
                .opacity(BUSY_OPACITY)
                .text_step(NOTICE_TEXT)
                .font_weight(FontWeight::MEDIUM)
                .child(progress),
        );
    }
    let item = item.children(row.word.map(|word| {
        div()
            .flex_none()
            .max_w(px(NOTICE_WORD_WIDTH))
            .truncate()
            .text_step(NOTICE_TEXT)
            .text_color(theme.text_tertiary)
            .child(word)
    }));
    match row.action {
        Some(action) => item.child(notice_button(
            SharedString::from(format!("machine-action-{}", row.machine)),
            SharedString::from(format!("{} {name}", action.label())),
            SharedString::from(action.label()),
            theme,
            move |_, window, cx| on_action(action, window, cx),
        )),
        None => item,
    }
}

fn connected_row(name: &str, theme: &minicode_theme::Theme) -> NoticeRow {
    NoticeRow::new(
        SharedString::from(format!("connected-{name}")),
        machine_icon(theme),
        name.to_owned(),
    )
    .child(
        div()
            .flex()
            .items_center()
            .gap(px(NOTICE_CHECK_GAP))
            .text_step(NOTICE_TEXT)
            .text_color(theme.done)
            .child(Icon::new(HugeIcon::Check, px(NOTICE_CHECK), theme.done))
            .child("Connected"),
    )
}

pub(crate) fn touch_without_scroll(event: &gpui::ScrollWheelEvent) -> bool {
    event.delta.pixel_delta(gpui::px(1.)) == gpui::Point::default()
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod flow;

#[cfg(all(test, target_os = "macos"))]
mod scroll_perf_tests;

#[cfg(all(test, target_os = "macos"))]
mod animation_perf_tests;

#[cfg(all(test, target_os = "macos"))]
mod fling_perf_tests;

#[cfg(all(test, target_os = "macos"))]
mod owner_scale_perf_tests;

#[cfg(all(test, target_os = "macos"))]
mod chat_preferences_tests;

#[cfg(all(test, target_os = "macos"))]
mod inbox_perf_tests;

#[cfg(all(test, target_os = "macos"))]
mod settings_apply_perf_tests;

#[cfg(all(test, target_os = "macos"))]
mod settings_scroll_perf_tests;

#[cfg(all(test, target_os = "macos"))]
mod mascot_capture_tests;

#[cfg(test)]
mod project_mark_tests;

#[cfg(test)]
mod startup_tests;

#[cfg(all(test, target_os = "macos"))]
mod project_identity_capture_tests;

#[cfg(all(test, target_os = "macos"))]
mod popup_capture_tests;

#[cfg(all(test, target_os = "macos"))]
mod memory_perf_tests;

#[cfg(all(test, target_os = "macos"))]
mod orb_style_capture_tests;

#[cfg(all(test, target_os = "macos"))]
mod feed_send_capture_tests;

#[cfg(all(test, target_os = "macos"))]
mod automation_capture_tests;

#[cfg(all(test, target_os = "macos"))]
mod visuals_capture_tests;

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use minicode_connection::machines::{MachineId, Machines};
    use minicode_connection::minicode_protocol::organization::PinsView;
    use serde_json::json;

    use super::*;

    fn snapshot<T: minicode_connection::minicode_protocol::Topic>(
        data: T::Snapshot,
    ) -> Result<Step<T>, String> {
        Ok(Step::Snapshot {
            data,
            cursor: "1".into(),
        })
    }

    fn world() -> Vec<Feed> {
        let summary = |id: &str| {
            json!({
                "id": id, "projectId": "p", "revision": 1, "status": "idle", "createdAt": 0,
                "updatedAt": 0, "title": id, "harness": "claude", "cwd": "/work/p",
                "model": "", "runtimeMode": "supervised"
            })
        };
        let sessions = serde_json::from_value(json!([summary("a"), summary("b"), summary("c")]))
            .expect("sessions");
        let folders = serde_json::from_value(json!({
            "revision": 1,
            "folders": [{ "id": "f", "projectId": "p", "name": "Review", "collapsed": false, "sort": 0, "sessionIds": ["b"] }]
        }))
        .expect("folders");
        let pins = PinsView {
            project_id: "p".into(),
            session_ids: vec!["a".into()],
        };
        vec![
            Feed::Machines(snapshot(Vec::new())),
            Feed::Projects {
                env: None,
                step: snapshot(
                    serde_json::from_value(json!([{ "id": "p", "cwd": "/work/p", "name": "p" }]))
                        .expect("projects"),
                ),
            },
            Feed::Restore(Ok(None)),
            Feed::Reminders(Ok(Vec::new())),
            Feed::Sessions {
                project_id: "p".into(),
                step: snapshot(sessions),
            },
            Feed::Folders {
                project_id: "p".into(),
                step: snapshot(folders),
            },
            Feed::Pins {
                project_id: "p".into(),
                step: snapshot(pins),
            },
        ]
    }

    fn open(
        cx: &mut TestAppContext,
    ) -> (Entity<Workspace>, &mut VisualTestContext, tempfile::TempDir) {
        let data = tempfile::tempdir().expect("a temporary data root");
        let settings = DeviceSettings::load(data.path());
        let (workspace, cx) =
            cx.add_window_view(|_, cx| Workspace::new(None, settings, None, None, false, cx));
        workspace.update(cx, |workspace, cx| {
            workspace.environment_id = Some("env".into());
            workspace.shown_connection = ConnectionState::Connected;
            for item in world() {
                workspace.apply(item, cx);
            }
        });
        cx.run_until_parked();
        (workspace, cx, data)
    }

    pub(in crate::workspace) fn unconnected_machine(cx: &mut VisualTestContext) -> Machine {
        let runtime = minicode_connection::runtime().expect("the connection runtime");
        let machines =
            cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
        Machine {
            machines,
            id: MachineId::local(),
        }
    }

    fn outline(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<String> {
        workspace.read_with(cx, |workspace, _| {
            workspace
                .rail_items
                .iter()
                .map(|item| match &item.key {
                    RailKey::Header(section) => format!("header {section}"),
                    RailKey::Session { id, .. } => format!("row {id}"),
                    RailKey::NewSession(section) => format!("new {section}"),
                })
                .collect()
        })
    }

    #[gpui::test]
    fn pinned_folds_on_this_device_and_a_daemon_folder_folds_at_once_until_its_write_fails(
        cx: &mut TestAppContext,
    ) {
        let (workspace, cx, _data) = open(cx);
        workspace.update(cx, |workspace, cx| {
            workspace.set_session_sort(
                minicode_app_client::rules::navigator::SessionSort::Priority,
                cx,
            )
        });
        let machine = unconnected_machine(cx);
        workspace.update(cx, |workspace, _| workspace.machine = Some(machine));
        let full = [
            "header pinned",
            "row a",
            "header folder:/work/p:f",
            "row b",
            "new folder:/work/p:f",
            "row c",
        ];
        assert_eq!(outline(&workspace, cx), full);
        workspace.update(cx, |workspace, cx| workspace.toggle_section("pinned", cx));
        assert_eq!(
            outline(&workspace, cx),
            [
                "header pinned",
                "header folder:/work/p:f",
                "row b",
                "new folder:/work/p:f",
                "row c"
            ]
        );
        workspace.update(cx, |workspace, cx| {
            workspace.toggle_section("pinned", cx);
            workspace.toggle_section("folder:/work/p:f", cx)
        });
        assert_eq!(
            outline(&workspace, cx),
            ["header pinned", "row a", "header folder:/work/p:f", "row c"]
        );
        cx.run_until_parked();
        assert_eq!(outline(&workspace, cx), full);
        workspace.read_with(cx, |workspace, cx| {
            assert!(workspace.problems.is_empty(), "{:?}", workspace.problems);
            assert_eq!(workspace.cards.action_keys(cx), ["save-folders-p"]);
        });
    }

    #[gpui::test]
    fn a_press_in_the_list_holds_the_rows_until_it_is_released(cx: &mut TestAppContext) {
        let (workspace, cx, _data) = open(cx);
        let held = |workspace: &Entity<Workspace>, cx: &mut VisualTestContext| {
            workspace.read_with(cx, |workspace, _| {
                let held = workspace.held.as_ref().expect("a hold");
                (held.frame().current.clone(), held.next_deadline_ms())
            })
        };
        let before = held(&workspace, cx).0;
        let working = serde_json::from_value(json!([{
            "id": "c", "projectId": "p", "revision": 2, "status": "running", "createdAt": 0,
            "updatedAt": 0, "title": "c", "harness": "claude", "cwd": "/work/p",
            "model": "", "runtimeMode": "supervised"
        }]))
        .expect("sessions");
        workspace.update(cx, |workspace, cx| {
            workspace.press_list(cx);
            workspace.apply(
                Feed::Sessions {
                    project_id: "p".into(),
                    step: snapshot(working),
                },
                cx,
            );
        });
        let live = workspace.read_with(cx, |workspace, _| {
            live_priorities(&workspace.sessions, None)
        });
        assert_ne!(live, before);
        assert_eq!(held(&workspace, cx), (before.clone(), None));
        workspace.update(cx, |workspace, cx| workspace.release_list(cx));
        let (shown, deadline) = held(&workspace, cx);
        assert_eq!(shown, before);
        assert!(
            deadline.is_some(),
            "the release lets the change through on the hold's clock"
        );
    }

    #[gpui::test]
    fn a_press_holds_working_place_until_release_without_holding_row_data(cx: &mut TestAppContext) {
        let (workspace, cx, _data) = open(cx);
        let apply_rows = |workspace: &mut Workspace,
                          cx: &mut Context<Workspace>,
                          title: &str,
                          input: Option<i64>| {
            let rows = [("a", "a", 30, Some(30)), ("b", title, 20, input)].map(|(id, title, start, input)| json!({
                "id": id, "projectId": "p", "revision": input.unwrap_or(50), "status": "running", "createdAt": 0,
                "updatedAt": input.unwrap_or(50), "title": title, "harness": "claude", "cwd": "/work/p",
                "model": "", "runtimeMode": "supervised",
                "latestTurn": {"runId": if input.is_some() { id } else { "woke" }, "state": "running",
                    "startedAt": if input.is_some() { start } else { 50 }, "lastUserInputAt": input}
            }));
            workspace.apply(
                Feed::Sessions {
                    project_id: "p".into(),
                    step: snapshot(serde_json::from_value(json!(rows)).expect("working rows")),
                },
                cx,
            );
        };
        workspace.update(cx, |workspace, cx| {
            workspace
                .sessions
                .edit_folders("p", |folders| folders.clear());
            workspace
                .sessions
                .apply_pins(
                    "p",
                    PinsView {
                        project_id: "p".into(),
                        session_ids: Vec::new(),
                    },
                )
                .expect("no pins at the start");
            workspace.held = None;
            apply_rows(workspace, cx, "b", Some(20));
            workspace.set_session_sort(
                minicode_app_client::rules::navigator::SessionSort::Priority,
                cx,
            );
            workspace.press_list(cx);
        });
        assert_eq!(outline(&workspace, cx), ["row a", "row b"]);
        workspace.update(cx, |workspace, cx| {
            apply_rows(workspace, cx, "new title", Some(40));
        });
        let pressed = outline(&workspace, cx);
        workspace.read_with(cx, |workspace, _| {
            assert!(workspace.rail_items.iter().any(|row| matches!(&row.item, Item::Session(card) if card.id == "b" && card.title == "new title")));
        });
        workspace.update(cx, |workspace, cx| {
            apply_rows(workspace, cx, "new title", None);
        });
        let woken = outline(&workspace, cx);
        workspace.update(cx, |workspace, cx| workspace.release_list(cx));
        assert_eq!(
            [pressed, woken, outline(&workspace, cx)],
            [["row a", "row b"], ["row a", "row b"], ["row b", "row a"]]
        );
    }

    #[gpui::test]
    fn the_new_menu_takes_focus_and_its_first_item_opens_a_new_session_draft(
        cx: &mut TestAppContext,
    ) {
        let (workspace, cx, _data) = open(cx);
        let machine = unconnected_machine(cx);
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.machine = Some(machine);
            workspace.toggle_new_menu(window, cx)
        });
        cx.run_until_parked();
        assert!(workspace.read_with(cx, |workspace, _| workspace.menu.is_some()));
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        workspace.read_with(cx, |workspace, _| {
            assert!(workspace.menu.is_none());
            assert!(workspace.problems.is_empty(), "{:?}", workspace.problems);
            assert!(workspace.new_session_draft().is_some());
        });
    }

    #[gpui::test]
    fn clicking_a_row_opens_its_session_and_marks_it_active(cx: &mut TestAppContext) {
        let (workspace, cx, _data) = open(cx);
        let machine = unconnected_machine(cx);
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.machine = Some(machine);
            workspace.open_id("c", window, cx)
        });
        let open = workspace.read_with(cx, |workspace, cx| {
            workspace
                .open
                .as_ref()
                .map(|view| view.read(cx).row_id().to_owned())
        });
        assert_eq!(open.as_deref(), Some("c"));
    }
}
