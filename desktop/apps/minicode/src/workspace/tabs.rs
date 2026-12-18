use crate::listing::row_limit;
use gpui::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::agent_tree::RowStatusTree;
use minicode_app_client::rules::labels::session_display_title;
use minicode_app_client::rules::paths::project_name;
use minicode_app_client::rules::session_list::{
    SessionRowStatus, waits_for_answer, with_session_activity,
};
use minicode_app_client::rules::work_hold::settling_work;
use minicode_app_client::rules::workspace_tabs::{
    FilePaneTab, WorkspaceTab, focused_file_tab, is_changes_tab, is_commit_tab, is_review_tab,
    is_session_changes_tab, is_subagent_tab, is_terminal_tab,
};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::agent::ActiveSession;
use minicode_connection::minicode_protocol::sessions::{Block, HostSessionSummary};
use minicode_theme::Theme;
use minicode_ui::a11y::Named;
use minicode_ui::file_icon::file_type_icon;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::tabs::TabSpec;
use minicode_ui::{Orb, OrbState, orb_family};

pub const NEW_SESSION: &str = "New session";
const UNSAVED_CHANGES: &str = "Unsaved changes";
const RESPONSE_COMPLETE: &str = "Response complete";
const BACKGROUND: &str = "Background";
const LIMIT_REACHED: &str = "Limit reached";
const ICON: f32 = 14.;
const ORB_GAP: f32 = 4.;
const ICON_STROKE: f32 = 1.75;
const DIMMED: f32 = 0.55;
const ARCHIVE_ICON: f32 = 13.;
const ARCHIVE_GAP: f32 = 2.;

pub fn file_label(file: &FilePaneTab) -> String {
    if is_changes_tab(file) {
        return "Changes".into();
    }
    if is_session_changes_tab(file) {
        return "Session Changes".into();
    }
    if let Some(artifact) = &file.artifact {
        let title = artifact.title.trim();
        return if title.is_empty() {
            crate::artifacts::artifact_label(artifact.kind).into()
        } else {
            title.to_owned()
        };
    }
    if let Some(commit) = file.commit.as_ref().filter(|_| is_commit_tab(file)) {
        let subject = commit.subject.trim();
        return if subject.is_empty() {
            commit.short_sha.clone()
        } else {
            subject.to_owned()
        };
    }
    if let Some(subagent) = file.subagent.as_ref().filter(|_| is_subagent_tab(file)) {
        let title = subagent.title.trim();
        return if title.is_empty() {
            "Subagent".into()
        } else {
            title.to_owned()
        };
    }
    let name = file
        .path
        .rsplit('/')
        .next()
        .unwrap_or(&file.path)
        .to_owned();
    if is_review_tab(file) {
        format!("{name} (Working Tree)")
    } else {
        name
    }
}

fn file_icon(file: &FilePaneTab, active: bool, theme: &Theme) -> AnyElement {
    let ink = if active {
        theme.text
    } else {
        theme.text_tertiary
    };
    let glyph = if is_terminal_tab(file) {
        Some(HugeIcon::Terminal)
    } else if is_subagent_tab(file) {
        Some(HugeIcon::Bot)
    } else if is_changes_tab(file) || is_commit_tab(file) || is_review_tab(file) {
        Some(HugeIcon::GitCompare)
    } else {
        None
    };
    match glyph {
        Some(glyph) => Icon::new(glyph, px(ICON), ink)
            .stroke(ICON_STROKE)
            .into_any_element(),
        None => {
            let name = match &file.artifact {
                Some(artifact) => crate::artifacts::artifact_icon_name(artifact.kind),
                None => file.path.rsplit('/').next().unwrap_or(&file.path),
            };
            div()
                .when(!active, |icon| icon.opacity(DIMMED))
                .child(file_type_icon(name, px(ICON)))
                .into_any_element()
        }
    }
}

pub struct Presented {
    pub label: String,
    pub tooltip: String,
}

fn tab_file_labels(tab: &WorkspaceTab) -> Vec<String> {
    let panes: Vec<_> = tab
        .editor_panes
        .iter()
        .filter(|pane| pane.id == tab.focused_id)
        .chain(
            tab.editor_panes
                .iter()
                .filter(|pane| pane.id != tab.focused_id),
        )
        .collect();
    let actives = panes.iter().filter_map(|pane| {
        pane.files
            .iter()
            .find(|file| file.id == pane.active_file_id)
    });
    let all = panes.iter().flat_map(|pane| &pane.files);
    let mut seen = std::collections::HashSet::new();
    actives
        .chain(all)
        .filter(|file| {
            seen.insert(if file.terminal {
                format!("terminal:{}", file.id)
            } else {
                file.path.clone()
            })
        })
        .map(file_label)
        .collect()
}

pub struct SavedTab {
    pub title: String,
    pub harness: HarnessId,
    pub cwd: String,
}

pub fn present(tab: &WorkspaceTab, row: Option<&HostSessionSummary>, dirty: bool) -> Presented {
    labelled(
        tab,
        row.map(|row| (row.title.as_str(), &row.harness, row.cwd.as_str())),
        dirty,
    )
}

pub(super) fn with_saved_title(
    mut spec: TabSpec,
    tab: &WorkspaceTab,
    saved: &SavedTab,
    dirty: bool,
) -> TabSpec {
    let Presented { label, tooltip } = labelled(
        tab,
        Some((saved.title.as_str(), &saved.harness, saved.cwd.as_str())),
        dirty,
    );
    spec.label = label.into();
    spec.accessible_name(tooltip.clone()).tooltip(tooltip)
}

fn labelled(
    tab: &WorkspaceTab,
    session: Option<(&str, &HarnessId, &str)>,
    dirty: bool,
) -> Presented {
    let title = session
        .map(|(title, harness, _)| session_display_title(title, harness).trim().to_owned())
        .filter(|title| !title.is_empty());
    let files = tab_file_labels(tab);
    let label = title
        .clone()
        .or_else(|| files.first().cloned())
        .unwrap_or_else(|| NEW_SESSION.to_owned());
    let project = match (session, focused_file_tab(tab)) {
        (Some((_, _, cwd)), _) => project_name(cwd),
        (None, Some(file)) => project_name(file.project_cwd.as_deref().unwrap_or(&file.cwd)),
        (None, None) => "~",
    };
    let mut tooltip = vec![project.to_owned()];
    tooltip.extend(title);
    if !files.is_empty() {
        tooltip.push(files.join(", "));
    }
    if dirty {
        tooltip.push(UNSAVED_CHANGES.to_owned());
    }
    Presented {
        label,
        tooltip: tooltip.join(" · "),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabActivity {
    Working,
    Sending,
    Background,
    Attention,
    Question,
    Error,
    Done,
    Limit { work: Option<OrbState> },
    Idle,
}

pub fn tab_activity(
    row: &HostSessionSummary,
    status: SessionRowStatus,
    active: bool,
) -> TabActivity {
    match status {
        SessionRowStatus::Needs if waits_for_answer(row) => TabActivity::Question,
        SessionRowStatus::Needs => TabActivity::Attention,
        SessionRowStatus::Failed => TabActivity::Error,
        SessionRowStatus::Working => TabActivity::Working,
        SessionRowStatus::Sending => TabActivity::Sending,
        SessionRowStatus::Background => TabActivity::Background,
        SessionRowStatus::Unseen if !active => TabActivity::Done,
        _ => TabActivity::Idle,
    }
}

#[derive(IntoElement)]
struct ActivityOrb {
    id: String,
    session: String,
    state: OrbState,
    beside: Option<OrbState>,
}

impl RenderOnce for ActivityOrb {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = minicode_ui::orb::hold::status_clearing_done(
            format!("{}-held", self.id),
            self.state,
            self.state,
            window,
            cx,
        );
        let family = orb_family(cx);
        let phase = crate::transcript::phase_key(&self.session);
        let draw = |id: String, state| {
            Orb::new(id)
                .state(state)
                .size(px(ICON))
                .family(family)
                .flat()
                .in_step_with(&phase)
        };
        let beside = self
            .beside
            .map(|work| draw(format!("{}-work", self.id), work));
        let orb = draw(self.id, state);
        let orb = if state == OrbState::Done {
            orb.looping_done()
        } else {
            orb
        };
        #[cfg(test)]
        if state == OrbState::Idle && probe::HIDDEN_IDLE_ORB_LEFT_OUT.get() {
            return div().hidden();
        }
        div()
            .flex()
            .gap(px(ORB_GAP))
            .when(state == OrbState::Idle, |icon| icon.hidden())
            .child(orb)
            .children(beside)
    }
}

#[cfg(test)]
pub(crate) mod probe;

pub fn archived_tip(row: &HostSessionSummary, clock: &crate::listing::Clock) -> String {
    let words = minicode_app_client::rules::agent_rows::archived_label(row.archived_by.as_ref());
    match row.archived_at {
        Some(at) => format!(
            "{words} \u{b7} {}",
            minicode_app_client::rules::time::format_day_time(
                at,
                crate::automations::now_ms(),
                clock.format,
                &clock.tz,
                clock.text.as_ref(),
            )
        ),
        None => words.to_owned(),
    }
}

pub fn archive_mark(tab: &str, tip: String, theme: &Theme) -> AnyElement {
    let id = format!("tab-archived-{tab}");
    div()
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id.clone())
        .named(gpui::Role::Image, tip.clone())
        .flex_none()
        .ml(px(ARCHIVE_GAP))
        .tooltip(minicode_ui::tooltip::tooltip(tip))
        .child(Icon::new(
            HugeIcon::Archive,
            px(ARCHIVE_ICON),
            theme.text_faint,
        ))
        .into_any_element()
}

pub fn spec(
    tab: &WorkspaceTab,
    session: Option<(&HostSessionSummary, TabActivity)>,
    dirty: bool,
    active: bool,
    preview: bool,
    closable: bool,
    theme: &Theme,
) -> TabSpec {
    let Presented { label, tooltip } = present(tab, session.map(|(row, _)| row), dirty);
    let tooltip = match session.map(|(_, activity)| activity) {
        Some(TabActivity::Done) => format!("{tooltip} · {RESPONSE_COMPLETE}"),
        Some(TabActivity::Background) => format!("{tooltip} · {BACKGROUND}"),
        Some(TabActivity::Limit { .. }) => format!("{tooltip} · {LIMIT_REACHED}"),
        _ => tooltip,
    };
    let icon = match (session, focused_file_tab(tab)) {
        (Some((row, activity)), _) => Some(
            ActivityOrb {
                id: format!("tab-spin-{}", tab.id),
                session: row.id.clone(),
                state: match activity {
                    TabActivity::Working => OrbState::Working,
                    TabActivity::Sending => OrbState::Sending,
                    TabActivity::Background => OrbState::Background,
                    TabActivity::Attention => OrbState::Attention,
                    TabActivity::Question => OrbState::Question,
                    TabActivity::Error => OrbState::Error,
                    TabActivity::Done => OrbState::Done,
                    TabActivity::Limit { .. } => OrbState::Limit,
                    TabActivity::Idle => OrbState::Idle,
                },
                beside: match activity {
                    TabActivity::Limit { work } => work,
                    _ => None,
                },
            }
            .into_any_element(),
        ),
        (None, Some(file)) => Some(file_icon(file, active, theme)),
        (None, None) => Some(
            Icon::new(
                HugeIcon::Terminal,
                px(ICON),
                if active {
                    theme.text
                } else {
                    theme.text_tertiary
                },
            )
            .stroke(ICON_STROKE)
            .into_any_element(),
        ),
    };
    let spec = TabSpec::new(tab.id.clone(), label)
        .accessible_name(tooltip.clone())
        .tooltip(tooltip)
        .preview(preview)
        .dirty(dirty)
        .closable(closable);
    if let Some(icon) = icon {
        spec.icon(icon)
    } else {
        spec
    }
}

pub(super) struct TabStatuses<'a> {
    workspace: &'a super::Workspace,
    activity: Vec<ActiveSession>,
    agents: std::rc::Rc<RowStatusTree>,
}

impl TabStatuses<'_> {
    pub(super) fn session(
        &self,
        id: &str,
        shown: bool,
    ) -> Option<(HostSessionSummary, TabActivity)> {
        let raw = self.workspace.sessions.rows().find(|row| row.id == id)?;
        let row = with_session_activity(&[raw], &self.activity).pop()?;
        let row = self.workspace.delivery_tab_row(Some(&row))?.into_owned();
        let status = settling_work(&self.workspace.work_holds, id)
            .unwrap_or_else(|| self.agents.row_status(&row))
            .status;
        let live = self.workspace.live_limits.get(id).copied();
        let activity = match row_limit(&row, status, live) {
            Some(_) => TabActivity::Limit {
                work: match status {
                    SessionRowStatus::Working => Some(OrbState::Working),
                    SessionRowStatus::Background => Some(OrbState::Background),
                    _ => None,
                },
            },
            None => tab_activity(&row, status, shown),
        };
        Some((row, activity))
    }
}

impl super::Workspace {
    pub(super) fn strip_tabs(&self) -> Vec<&WorkspaceTab> {
        self.decks.tabs().iter().collect()
    }

    pub(super) fn tab_statuses(&self) -> TabStatuses<'_> {
        let activity = self
            .sessions
            .active_sessions(&crate::scope::MachineScope::All);
        let agents = self.agent_memo.borrow_mut().statuses(&self.sessions);
        TabStatuses {
            workspace: self,
            activity,
            agents,
        }
    }

    pub(super) fn title_tab_strip_visible(&self, cx: &gpui::App) -> bool {
        self.tab_strip_visible(&self.strip_tabs(), cx)
    }

    pub(super) fn tab_strip_visible(&self, tabs: &[&WorkspaceTab], cx: &gpui::App) -> bool {
        tabs.iter().any(|tab| {
            if tab.editor_panes.iter().any(|pane| !pane.files.is_empty())
                || crate::scope::unscoped(&tab.content_id).0.is_some()
                || self.held_creates.contains_key(&tab.content_id)
            {
                return true;
            }
            if self.new_sessions.contains_key(&tab.content_id) {
                return true;
            }
            !self.views.get(&tab.content_id).is_some_and(|(view, _)| {
                let view = view.read(cx);
                view.outgoing().is_empty()
                    && view.live().value().is_some_and(|host| {
                        !host.session.busy
                            && !host
                                .session
                                .blocks
                                .iter()
                                .any(|block| matches!(block.as_ref(), Block::User(_)))
                    })
            })
        })
    }
}

pub(super) fn strip_visible(has_nonblank_tab: bool, macos: bool) -> bool {
    has_nonblank_tab || !macos
}

pub fn context_close_ids(tabs: &[&WorkspaceTab], target: &str, action: &str) -> Vec<String> {
    let Some(index) = tabs.iter().position(|tab| tab.id == target) else {
        return Vec::new();
    };
    let ids = |tabs: &[&WorkspaceTab]| tabs.iter().map(|tab| tab.id.clone()).collect::<Vec<_>>();
    match action {
        "left" => ids(&tabs[..index]),
        "right" => ids(&tabs[index + 1..]),
        _ => tabs
            .iter()
            .filter(|tab| tab.id != target)
            .map(|tab| tab.id.clone())
            .collect(),
    }
}

const KEY_OWNING_CONTEXTS: [&str; 3] = ["Terminal", "CodeEditor", "ActionMenu"];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ComposerKeys {
    WhenEmpty,
    Always,
}

impl super::Workspace {
    pub(super) fn workspace_keys_free(
        &self,
        composer: ComposerKeys,
        window: &gpui::Window,
        cx: &gpui::App,
    ) -> bool {
        if !self.deck_shown()
            || self.settings_view.is_some()
            || !self.overlays.read(cx).layers().is_empty()
        {
            return false;
        }
        let stack = window.context_stack();
        let within = |name: &str| stack.iter().any(|context| context.contains(name));
        if KEY_OWNING_CONTEXTS.into_iter().any(within) {
            return false;
        }
        if !within(minicode_ui::field::KEY_CONTEXT) {
            return true;
        }
        self.shown_composer(cx).is_some_and(|entity| {
            let held = entity.read(cx);
            gpui::Focusable::focus_handle(held, cx).is_focused(window)
                && held.trigger().is_none()
                && (composer == ComposerKeys::Always || held.is_empty(cx))
        })
    }

    pub(super) fn clear_tab(
        &mut self,
        id: &str,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(tab) = self.decks.tabs().iter().find(|tab| tab.id == id) else {
            return;
        };
        if self.decks.active_id() != Some(id) || self.new_sessions.contains_key(&tab.content_id) {
            return;
        }
        let Some(project) = self
            .sessions
            .projects()
            .iter()
            .find(|project| project.rows.iter().any(|row| row.id == tab.content_id))
            .map(|project| project.cwd.clone())
        else {
            return;
        };
        let id = id.to_owned();
        self.new_session(Some(project), window, cx);
        if self.decks.tabs().iter().any(|tab| tab.id == id) {
            self.close_tab_now(&id, window, cx);
        }
    }

    pub(super) fn reopen_draft(
        &mut self,
        project_cwd: &str,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        let tab = self
            .new_sessions
            .iter()
            .filter(|(_, (draft, _))| {
                let draft = draft.read(cx);
                minicode_app_client::rules::workspace_tabs::same_project_path(
                    draft.cwd(),
                    project_cwd,
                ) && draft.composer().read(cx).draft(cx).is_some()
            })
            .find_map(|(shell, _)| {
                self.decks
                    .tabs()
                    .iter()
                    .find(|tab| &tab.content_id == shell)
                    .map(|tab| tab.id.clone())
            });
        let Some(tab) = tab else {
            return false;
        };
        self.select_tab(&tab, window, cx);
        true
    }

    pub(super) fn step_session(
        &mut self,
        delta: i32,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(current) = self
            .decks
            .active()
            .filter(|tab| tab.diff_focused != Some(true))
            .map(|tab| tab.focused_id.clone())
            .filter(|id| self.sessions.rows().any(|row| &row.id == id))
        else {
            return;
        };
        let ids = self
            .rail_items
            .iter()
            .filter_map(|item| match &item.item {
                crate::rail::Item::Session(card) => Some(card.id.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let Some(next) = minicode_app_client::rules::workspace_tabs::adjacent_item_id(
            &ids,
            Some(&current),
            delta,
        )
        .map(str::to_owned) else {
            return;
        };
        if next == current {
            return;
        }
        let row = self.sessions.rows().find(|row| row.id == next).cloned();
        if let Some(row) = row {
            self.open_clicked(&row, gpui::Modifiers::default(), window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use minicode_app_client::rules::workspace_tabs::{
        EditorPane, FilePaneTab, WorkspaceTab, new_file_tab,
    };

    use super::{TabActivity, present, spec, tab_activity};
    use minicode_app_client::rules::agent_tree::RowStatusTree;
    use minicode_connection::minicode_protocol::sessions::HostSessionSummary;
    use serde_json::json;

    #[gpui::test]
    fn every_projects_tabs_share_one_strip_and_reorder_across_projects(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::{Modifiers, MouseButton, point, px};
        let (workspace, cx, _data) = crate::workspace::narrow::tests::open(cx);
        cx.update(|window, _| window.activate_window());
        let tab = |id: &str, cwd: &str| {
            minicode_app_client::rules::workspace_tabs::new_editor_workspace_tab(
                id.into(),
                format!("pane-{id}"),
                new_file_tab(
                    format!("file-{id}"),
                    &format!("{cwd}/{id}.rs"),
                    cwd,
                    false,
                    None,
                    None,
                ),
            )
        };
        workspace.update(cx, |workspace, cx| {
            workspace.decks = crate::workspace::decks::Decks::restored(
                vec![
                    tab("a", "/work/p"),
                    tab("x", "/work/q"),
                    tab("b", "/work/p"),
                    tab("y", "/work/q"),
                    tab("c", "/work/p"),
                ],
                Some("a".into()),
            );
            cx.notify();
        });
        minicode_launch::testing::render_frame(cx);
        assert_eq!(
            workspace.read_with(cx, |workspace, _| workspace
                .strip_tabs()
                .iter()
                .map(|tab| tab.id.clone())
                .collect::<Vec<_>>()),
            ["a", "x", "b", "y", "c"],
            "the strip shows every open tab, whichever project the active one is in"
        );
        let from = cx
            .debug_bounds("title-tabs-tab-4")
            .expect("last visible tab")
            .center();
        let to = cx
            .debug_bounds("title-tabs-tab-0")
            .expect("first visible tab")
            .center();
        let none = Modifiers::none();
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.simulate_mouse_move(from + point(px(20.), px(0.)), Some(MouseButton::Left), none);
        cx.simulate_mouse_move(to, Some(MouseButton::Left), none);
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        cx.run_until_parked();
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(
                workspace
                    .decks
                    .tabs()
                    .iter()
                    .map(|tab| tab.id.as_str())
                    .collect::<Vec<_>>(),
                ["c", "a", "x", "b", "y"]
            );
            assert_eq!(workspace.decks.active_id(), Some("a"));
        });
    }

    #[gpui::test]
    fn the_strip_is_empty_without_a_deck_and_clicked_sessions_share_the_selected_tab(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workspace, cx, _data) = super::super::narrow::tests::open(cx);
        workspace.update(cx, |workspace, cx| {
            workspace.decks = super::super::decks::Decks::default();
            assert!(workspace.strip_tabs().is_empty());
            assert!(!workspace.title_tab_strip_visible(cx));
            let sessions = workspace.project_tab_sessions(cx);
            for session in &sessions {
                workspace.decks.open_clicked_session(&session.id);
            }
            let tabs = workspace.strip_tabs();
            assert_eq!(tabs.len(), 1);
            assert_eq!(
                tabs[0].content_id,
                sessions.last().expect("listed sessions").id
            );
            assert!(workspace.title_tab_strip_visible(cx));
        });
    }

    fn row(fields: serde_json::Value) -> HostSessionSummary {
        let mut summary = json!({
            "id":"one", "projectId":"project", "revision":1, "status":"idle", "createdAt":0,
            "updatedAt":2, "title":"Synthetic", "harness":"claude", "cwd":"/synthetic",
            "model":"claude:model", "runtimeMode":"supervised"
        });
        for (key, value) in fields.as_object().expect("fields") {
            summary[key] = value.clone();
        }
        serde_json::from_value(summary).expect("synthetic session summary")
    }

    fn alone(fields: serde_json::Value, active: bool) -> TabActivity {
        let session = row(fields);
        let extras = std::collections::HashMap::new();
        let status = RowStatusTree::new(&[&session], &[], &extras)
            .row_status(&session)
            .status;
        tab_activity(&session, status, active)
    }

    #[test]
    fn tabs_distinguish_foreground_background_approval_question_error_and_unseen_completion() {
        let agents = json!({"runningSubagents":1});
        assert_eq!(alone(json!({}), false), TabActivity::Idle);
        assert_eq!(alone(agents.clone(), false), TabActivity::Working);
        assert_eq!(
            alone(json!({"status":"running"}), false),
            TabActivity::Working
        );
        assert_eq!(
            alone(
                json!({"status":"running", "needsInput":true, "runningSubagents":1}),
                false
            ),
            TabActivity::Attention
        );
        assert_eq!(
            alone(
                json!({"status":"running", "needsInput":true, "runningSubagents":1,
                    "attention":{"kind":"question","title":"Which gate?"}}),
                false
            ),
            TabActivity::Question
        );
        let asks = json!({"status":"running", "openAsk":{"kind":"question","title":"Gate?"}});
        assert_eq!(alone(asks, true), TabActivity::Question);
        assert_eq!(alone(json!({"sending":true}), false), TabActivity::Sending);
        assert_eq!(
            alone(json!({"sending":true, "runningSubagents":1}), false),
            TabActivity::Working
        );
        let failed = json!({"latestTurn":{"runId":"run","state":"failed"}});
        assert_eq!(alone(failed.clone(), false), TabActivity::Error);
        assert_eq!(alone(failed, true), TabActivity::Error);
        assert_eq!(
            alone(
                json!({"latestTurn":{"runId":"run","state":"failed"}, "runningSubagents":1}),
                false
            ),
            TabActivity::Working
        );
        assert_eq!(
            alone(json!({"backgroundTasks":1}), false),
            TabActivity::Background
        );
        let finished = json!({"latestTurn":{"runId":"run","state":"settled"}, "seenAt":1});
        assert_eq!(alone(finished.clone(), false), TabActivity::Done);
        assert_eq!(alone(finished, true), TabActivity::Idle);
    }

    fn tab_and_rail(
        parents: &[&str],
        agents: serde_json::Value,
        cx: &mut gpui::TestAppContext,
    ) -> Vec<(
        TabActivity,
        minicode_app_client::rules::session_list::RowIndicatorKind,
    )> {
        use minicode_connection::minicode_protocol::sessions::SessionsListEvent;
        let (workspace, cx, _data) = super::super::narrow::tests::open(cx);
        workspace.update(cx, |workspace, cx| {
            let finished = parents.iter().map(
                |id| json!({"id":id, "latestTurn":{"runId":"run","state":"settled"}, "seenAt":9}),
            );
            let below = agents.as_array().expect("agent rows").iter().cloned();
            for fields in finished.chain(below) {
                let mut session = row(fields);
                session.project_id = "p".into();
                session.cwd = "/work/p".into();
                workspace
                    .sessions
                    .apply_event(
                        "p",
                        SessionsListEvent::Upsert {
                            session: Box::new(session),
                        },
                    )
                    .expect("upsert");
            }
            workspace.refresh_rail(cx);
        });
        workspace.read_with(cx, |workspace, _| {
            let statuses = workspace.tab_statuses();
            parents
                .iter()
                .map(|parent| {
                    let tab = statuses.session(parent, false).expect("the parent's tab").1;
                    let rail = workspace
                        .rail_items
                        .iter()
                        .find_map(|item| match &item.item {
                            crate::rail::Item::Session(card) if card.id == *parent => {
                                Some(card.indicator.kind)
                            }
                            _ => None,
                        })
                        .expect("the parent's rail row");
                    (tab, rail)
                })
                .collect()
        })
    }

    #[gpui::test]
    fn a_finished_session_with_a_busy_agent_below_draws_background_on_its_tab_like_its_rail_row(
        cx: &mut gpui::TestAppContext,
    ) {
        use minicode_app_client::rules::session_list::RowIndicatorKind;
        let agents = json!([
            {"id":"tasks-child", "parentSessionId":"tasks", "backgroundTasks":1},
            {"id":"deep-child", "parentSessionId":"deep"},
            {"id":"deep-grandchild", "parentSessionId":"deep-child", "status":"running"}
        ]);
        assert_eq!(
            tab_and_rail(&["tasks", "deep"], agents, cx),
            [(TabActivity::Background, RowIndicatorKind::Background); 2]
        );
    }

    #[gpui::test]
    fn a_session_whose_agent_waits_on_the_user_draws_attention_on_its_tab_like_its_rail_row(
        cx: &mut gpui::TestAppContext,
    ) {
        use minicode_app_client::rules::session_list::RowIndicatorKind;
        let agents = json!([
            {"id":"approval-child", "parentSessionId":"approval", "needsInput":true},
            {"id":"question-child", "parentSessionId":"question", "needsInput":true,
                "attention":{"kind":"question","title":"Which gate?"}}
        ]);
        assert_eq!(
            tab_and_rail(&["approval", "question"], agents, cx),
            [(TabActivity::Attention, RowIndicatorKind::Needs); 2]
        );
    }

    #[gpui::test]
    fn session_tabs_supply_an_orb_for_idle_and_active_sessions(cx: &mut gpui::TestAppContext) {
        let (_, cx, _data) = super::super::narrow::tests::open(cx);
        let tab = file_tab(vec![new_file_tab(
            "file".into(),
            "/synthetic/file.rs",
            "/synthetic",
            false,
            None,
            None,
        )]);
        let idle = row(json!({}));
        let working = row(json!({"status":"running"}));
        cx.update(|_, cx| {
            let look = *minicode_ui::theme(cx);
            assert!(
                spec(
                    &tab,
                    Some((&idle, TabActivity::Idle)),
                    false,
                    true,
                    false,
                    true,
                    &look
                )
                .icon
                .is_some()
            );
            assert!(
                spec(
                    &tab,
                    Some((&working, TabActivity::Working)),
                    false,
                    true,
                    false,
                    true,
                    &look
                )
                .icon
                .is_some()
            );
        });
    }

    #[test]
    fn linux_keeps_window_chrome_when_macos_hides_an_all_blank_strip() {
        assert!(!super::strip_visible(false, true));
        assert!(super::strip_visible(false, false));
        assert!(super::strip_visible(true, true));
        assert!(super::strip_visible(true, false));
    }

    fn file_tab(files: Vec<FilePaneTab>) -> WorkspaceTab {
        let pane = EditorPane {
            id: "pane".into(),
            active_file_id: files[0].id.clone(),
            files,
        };
        WorkspaceTab {
            id: "tab".into(),
            content_id: "pane".into(),
            focused_id: "pane".into(),
            editor_panes: vec![pane],
            kind: Default::default(),
            diff_open: None,
            diff_focused: None,
            agent: false,
            overview_open: false,
        }
    }

    #[test]
    fn a_file_tab_names_its_project_root_every_open_file_and_unsaved_changes() {
        let mut first = new_file_tab(
            "a".into(),
            "/repo-feature/src/a.rs",
            "/repo-feature",
            false,
            None,
            None,
        );
        first.project_cwd = Some("/repo".into());
        let second = new_file_tab(
            "b".into(),
            "/repo-feature/src/b.rs",
            "/repo-feature",
            false,
            None,
            None,
        );
        let tab = file_tab(vec![first, second]);
        let shown = present(&tab, None, true);
        assert_eq!(shown.label, "a.rs");
        assert_eq!(shown.tooltip, "repo · a.rs, b.rs · Unsaved changes");
        assert_eq!(present(&tab, None, false).tooltip, "repo · a.rs, b.rs");
    }
}
