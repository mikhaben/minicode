mod dialog;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    HighlightStyle, IntoElement, MouseButton, Render, SharedString, StyledText, Subscription, Task,
    Window, div, prelude::*, px,
};
use minibot_native::states::rows_skeleton;
use minicode_app_client::rules::agent_rows::AgentStatusFields;
use minicode_app_client::rules::labels::session_display_title;
use minicode_app_client::rules::session_search::{
    SESSION_MESSAGE_SEARCH_LIMIT_NOTE, SESSION_SEARCH_DEBOUNCE_MS, SearchTitle,
    merge_message_matches, message_search_terms, rank_session_search, term_ranges,
};
use minicode_app_client::rules::session_sync::{ListApplied, apply_session_list_event};
use minicode_connection::link::MachineStatus;
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::history::{
    SessionSearchHit, SessionSearchParams, SessionSearchResult, SessionsSearch,
};
use minicode_connection::minicode_protocol::sessions::{
    HostProject, HostSessionSummary, ProjectsTopic, ProjectsTopicParams, SessionsListParams,
    SessionsListSnapshot, SessionsListTopic,
};
use minicode_minibot_logic::rules::agent_reports::session_tone;
use minicode_minibot_logic::rules::agent_status::{AgentStatusView, AgentTone, agent_status};
use minicode_theme::MiniTokens;
use minicode_ui::focus;
use minicode_ui::modal::{self, Modal, Motion, Phase};
use minicode_ui::{Field, FieldEvent, FieldKind, Icon, LucideIcon, minibot_tokens};

use crate::activity;
use crate::app::card_ring;
use crate::island::MACHINE_NAME;
use crate::live::Live;
use crate::mascot;
use minibot_native::pressable::Pressable;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_12, PX_13, PX_14, PX_17, TextStep, TypeScaled};

pub const LABEL: &str = "Search";
pub const PLACEHOLDER: &str = "Search conversations and side chats";
pub const NO_MACHINES: &str = "No connected machines. Open Settings → Machines to connect.";
const LOADING_ROWS: usize = 3;
pub const LOADING: &str = "Loading conversations";
pub const SEARCHING: &str = "Searching messages…";
pub const NOTHING_MATCHES: &str = "Nothing matches";
pub const NO_CONVERSATIONS: &str = "No conversations";
pub const UNAVAILABLE: &str = "Message search unavailable.";
const CLOSE: &str = "Close search";
const SEARCH_LIMIT: u32 = 80;

const WIDTH: f32 = 640.;
const SIDE_ROOM: f32 = 32.;
const TOP_SHARE: f32 = 0.14;
const HEIGHT_SHARE: f32 = 0.7;
const PAD: f32 = 8.;
const INPUT_HEIGHT: f32 = 60.;
const INPUT_PAD: f32 = 16.;
const INPUT_GAP: f32 = 12.;
const INPUT_SIZE: TextStep = PX_17.with_leading(crate::INTER_NORMAL_LEADING);
const ICON: f32 = 18.;
const CLOSE_SIZE: f32 = 36.;
const LIST_GAP: f32 = 16.;
const LIST_TOP: f32 = 16.;
const LIST_X: f32 = 4.;
const LIST_BOTTOM: f32 = 8.;
const ROW_GAP: f32 = 2.;
const CAP_SIZE: TextStep = PX_13;
const CAP_X: f32 = 8.;
const CAP_BOTTOM: f32 = 4.;
const ROW_HEIGHT: f32 = 54.;
const ROW_MARGIN_Y: f32 = 4.;
const ROW_PAD: f32 = 8.;
const ROW_INNER_GAP: f32 = 12.;
const LEAD: f32 = 32.;
const FACE: f32 = 30.;
const TITLE_SIZE: TextStep = PX_14;
const LINE_SIZE: TextStep = PX_13;
const LINE_GAP: f32 = 8.;
const STATUS_SLOT: f32 = 16.;
const NOTE_SIZE: TextStep = PX_12;
const NOTE_X: f32 = 8.;
const NOTE_Y: f32 = 4.;
const EMPTY_SIZE: TextStep = PX_14;
const EMPTY_PAD: f32 = 24.;
const ALERT_SIZE: TextStep = PX_14;
const ALERT_PAD: f32 = 12.;
const ALERT_LEAD: f32 = 16.;
const PANEL_PAD: f32 = 24.;
const PANEL_GAP: f32 = 16.;
const PANEL_TILE: f32 = 52.;
const PANEL_ICON: f32 = 24.;
const PANEL_TITLE: TextStep = PX_17;
const DISABLED: f32 = 0.4;

pub struct Picked {
    pub machine: MachineId,
    pub row: HostSessionSummary,
    pub block_id: Option<String>,
}

impl EventEmitter<Picked> for SearchDialog {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    Owner {
        owner: String,
        child: String,
        block_id: Option<String>,
    },
    Session {
        session_id: String,
        block_id: Option<String>,
    },
}

pub fn route(picked: &Picked) -> Route {
    if let Some(owner) = &picked.row.parent_session_id {
        return Route::Owner {
            owner: owner.clone(),
            child: picked.row.id.clone(),
            block_id: picked.block_id.clone(),
        };
    }
    Route::Session {
        session_id: picked.row.id.clone(),
        block_id: picked.block_id.clone(),
    }
}

struct ProjectRows {
    id: String,
    rows: Vec<HostSessionSummary>,
    fresh: bool,
    error: Option<String>,
    feed: Option<Task<()>>,
}

struct MachineIndex {
    id: MachineId,
    online: bool,
    name: String,
    projects: Vec<ProjectRows>,
    loaded: bool,
    catalog_error: Option<String>,
    _feed: Option<Task<()>>,
}

impl MachineIndex {
    fn rows(&self) -> Vec<HostSessionSummary> {
        self.projects
            .iter()
            .flat_map(|project| project.rows.iter().cloned())
            .collect()
    }

    fn error(&self) -> Option<&str> {
        self.catalog_error.as_deref().or_else(|| {
            self.projects
                .iter()
                .find_map(|project| project.error.as_deref())
        })
    }

    fn fresh(&self, project_id: &str) -> bool {
        self.online
            && self
                .projects
                .iter()
                .any(|project| project.id == project_id && project.fresh)
    }
}

struct Found {
    query: String,
    hits: HashMap<String, SessionSearchHit>,
    truncated: bool,
    error: Option<String>,
}

struct Shown {
    phase: Phase,
    since: Instant,
}

pub struct SearchDialog {
    live: Entity<Live>,
    field: Entity<Field>,
    query: String,
    shown: Option<Shown>,
    opener: Option<FocusHandle>,
    modal_focus: minicode_ui::modal::ModalFocus,
    indexes: Vec<MachineIndex>,
    found: HashMap<MachineId, Found>,
    searches: HashMap<MachineId, Task<()>>,
    leave: Option<Task<()>>,
    _machines: Option<Subscription>,
}

fn end_text(prefix: &str, reason: &str) -> String {
    format!("{prefix}: {reason}")
}

pub fn machine_name(id: &MachineId, home: Option<&MachineId>, cx: &App) -> String {
    if *id == MachineId::local() {
        return "This Mac".into();
    }
    if cx.has_global::<crate::app::capture_home::FixtureMachineNames>()
        && let Some(name) = crate::app::capture_home::fixture_machine_name(id)
    {
        return name.into();
    }
    let peer = cx
        .try_global::<minibot_native::machine_services::MachineServices>()
        .and_then(|services| {
            services
                .peers
                .read(cx)
                .peer(id)
                .map(|peer| peer.name.clone())
        });
    peer.unwrap_or_else(|| {
        if home == Some(id) {
            MACHINE_NAME.into()
        } else {
            id.0.clone()
        }
    })
}

fn note_line(t: &MiniTokens, key: &str, text: &str) -> AnyElement {
    let selector = format!("search-note-{key}");
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .px(px(NOTE_X))
        .py(px(NOTE_Y))
        .text_color(t.ink3)
        .text_step(NOTE_SIZE)
        .child(text.to_owned())
        .into_any_element()
}

fn empty_panel(t: &MiniTokens, key: &str, title: &'static str) -> AnyElement {
    let selector = format!("search-empty-{key}");
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(PANEL_GAP))
        .w_full()
        .p(px(PANEL_PAD))
        .child(
            div()
                .size(px(PANEL_TILE))
                .flex()
                .items_center()
                .justify_center()
                .rounded(t.r_sm)
                .bg(t.sunk)
                .child(Icon::new(
                    LucideIcon::MessagesSquare,
                    px(PANEL_ICON),
                    t.ink2,
                )),
        )
        .child(
            div()
                .text_color(t.ink)
                .text_step(PANEL_TITLE)
                .font_weight(FontWeight(600.))
                .child(title),
        )
        .into_any_element()
}

fn snippet(t: &MiniTokens, preview: &str, query: &str) -> AnyElement {
    let highlights = term_ranges(preview, query)
        .into_iter()
        .map(|range| {
            (
                range,
                HighlightStyle {
                    color: Some(t.accent),
                    ..HighlightStyle::default()
                },
            )
        })
        .collect::<Vec<_>>();
    div()
        .truncate()
        .text_color(t.ink2)
        .text_step(LINE_SIZE)
        .child(StyledText::new(preview.to_owned()).with_highlights(highlights))
        .into_any_element()
}

fn status_line(
    t: &MiniTokens,
    row: &HostSessionSummary,
    view: &AgentStatusView,
    selector: &str,
) -> AnyElement {
    let color = match view.tone {
        AgentTone::Done | AgentTone::Stopped => t.ink3,
        _ => t.ink2,
    };
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(LINE_GAP))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_step(LINE_SIZE)
        .text_color(t.ink2)
        .child(format!("{} ·", row.harness.as_str()))
        .child(
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(LINE_GAP))
                .font_weight(FontWeight(500.))
                .text_color(color)
                .when(view.tone == AgentTone::Done, |line| {
                    line.child(activity::mark(
                        t,
                        view.tone,
                        view.work.live,
                        format!("{selector}-done"),
                    ))
                })
                .child(view.work.label.clone()),
        )
        .into_any_element()
}

impl Render for SearchDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(shown) = &self.shown else {
            return div().into_any_element();
        };
        let t = minibot_tokens(cx).clone();
        let settings = Modal {
            id: "search".into(),
            scrim: t.dialog_backdrop,
            ease: t.ease,
            motion: Motion::Fade,
            blur: None,
            phase: shown.phase,
            opening: 0,
        };
        let viewport = window.viewport_size();
        let sheet = self.sheet(&t, viewport, cx);
        let trap = focus::trapped("search-trap", window, cx);
        let this = cx.weak_entity();
        modal::modal(
            window,
            cx,
            settings,
            &self.modal_focus,
            div().size_full().relative().child(
                div()
                    .absolute()
                    .top(viewport.height * TOP_SHARE)
                    .left_0()
                    .right_0()
                    .px(px(SIDE_ROOM))
                    .flex()
                    .justify_center()
                    .child(trap.w_full().max_w(px(WIDTH)).child(sheet)),
            ),
            move |window, cx| {
                let _gone = this.update(cx, |dialog, cx| dialog.close(window, cx));
            },
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use serde_json::json;

    use super::*;

    type Pick = (String, Option<String>, Option<String>);

    fn wait_for(cx: &mut VisualTestContext, mut ready: impl FnMut(&mut VisualTestContext) -> bool) {
        let started = Instant::now();
        while !ready(cx) {
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "the mock index settles"
            );
            cx.run_until_parked();
            std::thread::yield_now();
        }
    }

    fn summary(
        id: &str,
        project: &str,
        title: &str,
        extra: serde_json::Value,
    ) -> HostSessionSummary {
        let mut row = json!({
            "id": id, "projectId": project, "revision": 1, "status": "idle", "createdAt": 1,
            "updatedAt": 1, "title": title, "harness": "claude", "cwd": "/tmp/p",
            "model": "", "runtimeMode": "supervised",
        });
        if let (Some(row), Some(extra)) = (row.as_object_mut(), extra.as_object()) {
            row.extend(extra.clone());
        }
        serde_json::from_value(row).expect("summary")
    }

    fn hit(session: &str, block: &str, preview: &str) -> SessionSearchHit {
        serde_json::from_value(json!({
            "kind": "message", "sessionId": session, "cwd": "/tmp/p", "harness": "claude",
            "title": "", "updatedAt": 1, "blockId": block, "preview": preview,
        }))
        .expect("hit")
    }

    fn index(
        id: &str,
        loaded: bool,
        projects: Vec<(&str, bool, Vec<HostSessionSummary>)>,
    ) -> MachineIndex {
        MachineIndex {
            id: MachineId(id.into()),
            online: true,
            name: id.to_uppercase(),
            projects: projects
                .into_iter()
                .map(|(id, fresh, rows)| ProjectRows {
                    id: id.into(),
                    rows,
                    fresh,
                    error: None,
                    feed: None,
                })
                .collect(),
            loaded,
            catalog_error: None,
            _feed: None,
        }
    }

    fn opened(cx: &mut TestAppContext) -> (Entity<SearchDialog>, &mut VisualTestContext) {
        cx.update(|cx| crate::app::apply_theme(minicode_theme::MiniMode::Night, cx));
        let runtime = minicode_connection::runtime().expect("runtime");
        let handle = runtime.handle().clone();
        let live = cx.new(|cx| Live::new(None, &handle, cx));
        let (dialog, cx) = cx.add_window_view(|_, cx| SearchDialog::new(live, cx));
        cx.update(|window, cx| dialog.update(cx, |dialog, cx| dialog.open(window, cx)));
        cx.run_until_parked();
        (dialog, cx)
    }

    fn drawn(cx: &mut VisualTestContext, selector: String) -> bool {
        cx.debug_bounds(Box::leak(selector.into_boxed_str()))
            .is_some()
    }

    fn row_order(
        dialog: &Entity<SearchDialog>,
        cx: &mut VisualTestContext,
        machine: &str,
    ) -> Vec<String> {
        dialog.read_with(cx, |dialog, _| {
            let index = dialog
                .indexes
                .iter()
                .find(|index| index.id.0 == machine)
                .expect("machine");
            let rows = index.rows();
            let titles: Vec<SearchTitle> = rows
                .iter()
                .map(|row| SearchTitle::new(&row.title))
                .collect();
            let hits = dialog.current(&index.id).map(|found| &found.hits);
            rank_session_search(&rows, &titles, &dialog.query, |row| {
                hits.is_some_and(|hits| hits.contains_key(&row.id))
            })
            .into_iter()
            .map(|row| row.id.clone())
            .collect()
        })
    }

    #[test]
    fn picks_open_chats_even_archived_children_in_their_owner_and_messages_at_their_block() {
        let pick = |row: HostSessionSummary, block: Option<&str>| {
            route(&Picked {
                machine: MachineId("studio".into()),
                row,
                block_id: block.map(str::to_owned),
            })
        };
        let plan = summary("plan", "p1", "Plan", json!({}));
        assert_eq!(
            pick(
                summary("old", "p1", "Old", json!({"archived": true})),
                Some("b")
            ),
            Route::Session {
                session_id: "old".into(),
                block_id: Some("b".into())
            },
            "an archived chat opens for reading, not the archive list"
        );
        assert_eq!(
            pick(
                summary("kid", "p1", "Kid", json!({"parentSessionId": "plan"})),
                None
            ),
            Route::Owner {
                owner: "plan".into(),
                child: "kid".into(),
                block_id: None,
            }
        );
        assert_eq!(
            pick(
                summary("deep", "p1", "Deep", json!({"parentSessionId": "nested"})),
                Some("b2")
            ),
            Route::Owner {
                owner: "nested".into(),
                child: "deep".into(),
                block_id: Some("b2".into()),
            },
            "a nested helper opens in its immediate owner's panel"
        );
        assert_eq!(
            pick(plan, Some("blk")),
            Route::Session {
                session_id: "plan".into(),
                block_id: Some("blk".into())
            }
        );
    }

    #[gpui::test]
    fn the_dialog_keeps_its_width_when_its_content_is_narrow(cx: &mut TestAppContext) {
        let (_, cx) = opened(cx);
        cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(900.)));
        cx.run_until_parked();
        let wide = cx.debug_bounds("search").expect("the dialog is drawn");
        assert_eq!(wide.size.width, gpui::px(WIDTH));
        cx.simulate_resize(gpui::size(gpui::px(500.), gpui::px(900.)));
        cx.run_until_parked();
        let narrow = cx.debug_bounds("search").expect("the dialog is drawn");
        assert_eq!(narrow.size.width, gpui::px(500. - 2. * SIDE_ROOM));
    }

    #[gpui::test]
    fn with_no_open_machine_the_dialog_says_how_to_connect(cx: &mut TestAppContext) {
        let (_, cx) = opened(cx);
        assert!(cx.debug_bounds("search").is_some());
        assert!(cx.debug_bounds("search-no-machines").is_some());
    }

    #[gpui::test]
    fn a_retained_offline_machine_keeps_its_search_rows_but_cannot_open_them(
        cx: &mut TestAppContext,
    ) {
        let (server, endpoint) = crate::live::tests::mock_flow::serve("home");
        let (live, runtime) = crate::live::tests::mock_flow::connect(cx, endpoint);
        cx.update(|cx| crate::app::apply_theme(minicode_theme::MiniMode::Night, cx));
        let (dialog, cx) = cx.add_window_view(|_, cx| SearchDialog::new(live.clone(), cx));
        cx.update(|window, cx| dialog.update(cx, |dialog, cx| dialog.open(window, cx)));
        wait_for(cx, |cx| {
            dialog.read_with(cx, |dialog, _| {
                dialog.indexes.iter().any(|index| {
                    index.loaded
                        && !index.rows().is_empty()
                        && index.projects.iter().all(|project| project.fresh)
                })
            })
        });
        let before = dialog.read_with(cx, |dialog, _| dialog.indexes[0].rows().len());
        let control = crate::support::mock_fault::FaultControl::open(runtime.handle(), &server);
        control.drop_link();
        wait_for(cx, |cx| {
            live.read_with(cx, |live, _| {
                !matches!(live.status, crate::live::Status::Open { .. })
            })
        });
        cx.run_until_parked();
        dialog.read_with(cx, |dialog, _| {
            assert_eq!(
                dialog.indexes.len(),
                1,
                "the retained machine stays in Search"
            );
            assert_eq!(dialog.indexes[0].rows().len(), before);
            assert!(!dialog.indexes[0].fresh(&dialog.indexes[0].rows()[0].project_id));
        });
        cx.update(|window, cx| {
            dialog.update(cx, |dialog, cx| {
                dialog.close(window, cx);
                dialog.open(window, cx);
            })
        });
        dialog.read_with(cx, |dialog, _| {
            assert_eq!(
                dialog.indexes[0].rows().len(),
                before,
                "reopening offline keeps cached titles"
            )
        });
    }

    #[gpui::test]
    fn each_machine_shows_loading_errors_empty_states_and_ranked_rows(cx: &mut TestAppContext) {
        let (dialog, cx) = opened(cx);
        dialog.update(cx, |dialog, cx| {
            let mut failed = index("broken", true, Vec::new());
            failed.catalog_error = Some("Projects unavailable: failed".into());
            dialog.indexes = vec![
                index("waiting", false, Vec::new()),
                failed,
                index("empty", true, vec![("p0", true, Vec::new())]),
                index(
                    "studio",
                    true,
                    vec![(
                        "p1",
                        true,
                        vec![
                            summary("weekly", "p1", "Weekly sync", json!({})),
                            summary("trip", "p1", "Trip notes", json!({"status": "running"})),
                            summary("old", "p1", "Old trip", json!({"archived": true})),
                        ],
                    )],
                ),
            ];
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("search-loading-waiting").is_some());
        assert!(cx.debug_bounds("search-error-broken").is_some());
        assert!(cx.debug_bounds("search-empty-empty").is_some());
        assert_eq!(row_order(&dialog, cx, "studio"), ["weekly", "trip", "old"]);
        assert!(
            drawn(cx, "search-row-studio-old".into()),
            "archived chats are found too"
        );
        dialog.update(cx, |dialog, cx| dialog.set_query("trip".into(), cx));
        cx.run_until_parked();
        assert_eq!(row_order(&dialog, cx, "studio"), ["trip", "old"]);
        assert!(!drawn(cx, "search-row-studio-weekly".into()));
        assert!(
            cx.debug_bounds("search-note-empty").is_some(),
            "a machine with no title match says it is searching messages"
        );
        dialog.update(cx, |dialog, cx| {
            for (id, truncated, error) in
                [("studio", true, None), ("empty", false, Some("offline"))]
            {
                dialog.found.insert(
                    MachineId(id.into()),
                    Found {
                        query: "trip".into(),
                        hits: [(
                            "weekly".to_owned(),
                            hit("weekly", "blk-9", "the trip to Paris"),
                        )]
                        .into_iter()
                        .collect(),
                        truncated,
                        error: error.map(str::to_owned),
                    },
                );
            }
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(row_order(&dialog, cx, "studio"), ["trip", "old", "weekly"]);
        assert!(
            cx.debug_bounds("search-note-studio-note").is_some(),
            "the limit note"
        );
        assert!(
            cx.debug_bounds("search-note-empty-note").is_some(),
            "the unavailable note"
        );
        assert!(
            cx.debug_bounds("search-empty-empty").is_some(),
            "searched, nothing matches"
        );
    }

    #[gpui::test]
    fn picking_a_row_closes_the_dialog_with_its_message_and_owner(cx: &mut TestAppContext) {
        let (dialog, cx) = opened(cx);
        let picks: Rc<RefCell<Vec<Pick>>> = Rc::default();
        let seen = picks.clone();
        cx.update(|_, cx| {
            cx.subscribe(&dialog, move |_, picked: &Picked, _| {
                seen.borrow_mut().push((
                    picked.row.id.clone(),
                    picked.block_id.clone(),
                    picked.row.parent_session_id.clone(),
                ));
            })
            .detach()
        });
        dialog.update(cx, |dialog, cx| {
            dialog.indexes = vec![index(
                "studio",
                true,
                vec![
                    (
                        "p1",
                        true,
                        vec![
                            summary("plan", "p1", "Plan", json!({})),
                            summary("helper", "p1", "Helper", json!({"parentSessionId": "plan"})),
                        ],
                    ),
                    (
                        "p2",
                        false,
                        vec![summary("stale", "p2", "Stale", json!({}))],
                    ),
                ],
            )];
            dialog.query = "helper".into();
            dialog.found.insert(
                MachineId("studio".into()),
                Found {
                    query: "helper".into(),
                    hits: [("helper".to_owned(), hit("helper", "blk-1", "helper"))]
                        .into_iter()
                        .collect(),
                    truncated: false,
                    error: None,
                },
            );
            cx.notify();
        });
        cx.run_until_parked();
        let stale = cx.debug_bounds("search-row-studio-stale");
        assert!(
            stale.is_none(),
            "a stale row only shows for a matching query"
        );
        let row = cx
            .debug_bounds("search-row-studio-helper")
            .expect("helper row");
        cx.simulate_click(row.center(), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            picks.borrow().as_slice(),
            [(
                "helper".to_owned(),
                Some("blk-1".to_owned()),
                Some("plan".to_owned())
            )]
        );
        assert!(!dialog.read_with(cx, |dialog, _| dialog.is_open()));
        dialog.update(cx, |dialog, cx| {
            dialog.shown = Some(Shown {
                phase: Phase::Entering,
                since: cx.background_executor().now(),
            });
            dialog.indexes = vec![index(
                "studio",
                true,
                vec![(
                    "p2",
                    false,
                    vec![summary("stale", "p2", "Stale", json!({}))],
                )],
            )];
            dialog.query = "stale".into();
            dialog.found.clear();
            cx.notify();
        });
        cx.run_until_parked();
        let stale = cx
            .debug_bounds("search-row-studio-stale")
            .expect("stale row");
        cx.simulate_click(stale.center(), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            picks.borrow().len(),
            1,
            "a row whose list is not fresh cannot be picked"
        );
    }

    #[gpui::test]
    fn control_audit_search_field_close_and_each_visible_result_route_the_selection(
        cx: &mut TestAppContext,
    ) {
        let (dialog, cx) = opened(cx);
        let picks = Rc::new(RefCell::new(Vec::new()));
        let received = picks.clone();
        cx.update(|_, cx| {
            cx.subscribe(&dialog, move |_, picked: &Picked, _| {
                received.borrow_mut().push(picked.row.id.clone());
            })
            .detach()
        });
        let rows: Vec<_> = [
            ("review-4", "Review atlas-api · 4"),
            ("review-7", "Review atlas-api · 7"),
            ("review-10", "Review atlas-api · 10"),
            ("harden", "Harden token refresh"),
            ("token", "Token fixer"),
            ("fixture", "Fixture builder"),
            ("docs", "Docs updater"),
            ("tests", "Test writer"),
        ]
        .into_iter()
        .map(|(id, title)| summary(id, "p1", title, json!({})))
        .collect();
        let populate = |cx: &mut VisualTestContext| {
            dialog.update(cx, |dialog, cx| {
                dialog.indexes = vec![index("studio", true, vec![("p1", true, rows.clone())])];
                cx.notify();
            })
        };
        populate(cx);
        cx.update(|window, _| window.activate_window());
        cx.simulate_input("token");
        cx.run_until_parked();
        assert_eq!(
            dialog.read_with(cx, |dialog, _| dialog.query.clone()),
            "token"
        );
        assert!(matches!(
            row_order(&dialog, cx, "studio").first().map(String::as_str),
            Some("token" | "harden")
        ));
        let close = cx.debug_bounds("search-close").expect("Close search");
        cx.simulate_click(close.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(!dialog.read_with(cx, |dialog, _| dialog.is_open()));
        for row in &rows {
            cx.update(|window, cx| dialog.update(cx, |dialog, cx| dialog.open(window, cx)));
            populate(cx);
            cx.simulate_resize(gpui::size(px(1440.), px(1400.)));
            cx.run_until_parked();
            let id = Box::leak(format!("search-row-studio-{}", row.id).into_boxed_str());
            let button = cx.debug_bounds(id).expect("search result");
            cx.simulate_click(button.center(), Modifiers::none());
            cx.run_until_parked();
            assert_eq!(picks.borrow_mut().pop().as_deref(), Some(row.id.as_str()));
            assert!(!dialog.read_with(cx, |dialog, _| dialog.is_open()));
        }
    }
}
