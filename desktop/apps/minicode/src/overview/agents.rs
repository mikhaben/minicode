use minicode_ui::focus::TracksButton;
use std::collections::HashMap;
use std::time::Duration;

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FontWeight, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, SharedString, Styled, Task, Window, div, prelude::*, px,
};
use minicode_app_client::rules::agent_rows::AgentRowStatus;
use minicode_app_client::rules::agent_tree::{
    ActiveAgentCounts, AgentTreeRow, count_active_agents, overview_agent_priority,
    overview_agent_status,
};
use minicode_app_client::rules::builtin_runs::{BuiltinRun, BuiltinRunState};
use minicode_app_client::rules::held_ticker::HeldTicker;
use minicode_app_client::rules::native_agents::{NativeStatusKind, native_agent_status};
use minicode_app_client::rules::session_list::{
    AGENT_PRIORITY, OrderEntry, SessionPlaces, order_sessions_by_priority, session_places,
};
#[cfg(test)]
use minicode_app_client::rules::work_status::WorkStatus;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::focus;
use minicode_ui::motion;
use minicode_ui::reorder::ReorderMotion;

use super::{CHANGE_ROW, META_TEXT, SessionOverview};
#[path = "agent_rows.rs"]
mod rows;
use crate::scope::Scope;
use crate::session_view::{SessionEvent, SessionView};
use crate::subagent_tab::OpenSubagent;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_14, TextStep, TypeScaled};
use rows::{AgentLine, RowStatus, agent_line};

const AGENT_TEXT: TextStep = PX_14;

type Priorities = HashMap<String, u8>;

struct HeldOrder {
    held: Option<HeldTicker<Priorities>>,
    places: SessionPlaces,
    hovered: bool,
    motion: ReorderMotion,
}

impl HeldOrder {
    fn new() -> HeldOrder {
        HeldOrder {
            held: None,
            places: SessionPlaces::new(),
            hovered: false,
            motion: ReorderMotion::default(),
        }
    }

    fn order(
        &mut self,
        rows: &[(String, u8, i64)],
        focused: bool,
        reduced: bool,
        now: i64,
    ) -> Vec<usize> {
        let live: Priorities = rows
            .iter()
            .map(|(id, priority, _)| (id.clone(), *priority))
            .collect();
        let held = match &mut self.held {
            Some(held) => {
                if self.hovered || focused {
                    held.stop();
                } else {
                    held.push(live.clone(), reduced, now);
                }
                held
            }
            None => self
                .held
                .insert(HeldTicker::new(live.clone(), HeldTicker::always_held, now)),
        };
        let shown = &held.frame().current;
        let entries: Vec<OrderEntry> = rows
            .iter()
            .map(|(id, priority, updated_at)| OrderEntry {
                key: id,
                pinned: false,
                updated_at: *updated_at,
                priority: shown.get(id).copied().unwrap_or(*priority),
            })
            .collect();
        let order = order_sessions_by_priority(&entries, &self.places, now);
        self.places = session_places(
            order.iter().map(|&index| &entries[index]),
            &self.places,
            now,
        );
        order
    }

    fn wake(&self) -> Option<i64> {
        self.held.as_ref().and_then(HeldTicker::next_deadline_ms)
    }
}

pub(super) struct AgentPane {
    epoch: std::time::Instant,
    minicode: HeldOrder,
    builtin: HeldOrder,
    wake: Option<Task<()>>,
}

impl AgentPane {
    pub(super) fn new(cx: &App) -> AgentPane {
        AgentPane {
            epoch: cx.background_executor().now(),
            minicode: HeldOrder::new(),
            builtin: HeldOrder::new(),
            wake: None,
        }
    }

    pub(super) fn reset(&mut self) {
        self.minicode = HeldOrder::new();
        self.builtin = HeldOrder::new();
    }

    fn now_ms(&self, cx: &App) -> i64 {
        cx.background_executor()
            .now()
            .saturating_duration_since(self.epoch)
            .as_millis() as i64
    }

    fn advance_orders(&mut self, cx: &App) {
        let now = self.now_ms(cx);
        for order in [&mut self.minicode, &mut self.builtin] {
            if let Some(held) = &mut order.held {
                held.advance(now);
            }
        }
    }
}

pub(super) fn agent_count(view: &SessionView) -> usize {
    view.agents().children.len() + view.builtin_runs().len()
}

pub(super) fn active_agents(view: &SessionView) -> ActiveAgentCounts {
    let children: Vec<&AgentTreeRow> = view.agents().children.iter().collect();
    let builtin = view
        .builtin_runs()
        .iter()
        .filter(|run| run.is_running())
        .count() as u32;
    count_active_agents(&children).with_running(builtin)
}

pub(super) fn running_agents(view: &SessionView) -> usize {
    active_agents(view).total() as usize
}

fn builtin_priority(run: &BuiltinRun) -> u8 {
    match &run.native {
        Some(native) => {
            let status = native_agent_status(native);
            if status.kind == NativeStatusKind::Waiting || status.failed {
                AGENT_PRIORITY.needs
            } else if status.kind == NativeStatusKind::Running {
                AGENT_PRIORITY.working
            } else {
                AGENT_PRIORITY.done
            }
        }
        None => match run.state {
            BuiltinRunState::Failed => AGENT_PRIORITY.needs,
            BuiltinRunState::Working => AGENT_PRIORITY.working,
            BuiltinRunState::Done | BuiltinRunState::Stopped => AGENT_PRIORITY.done,
        },
    }
}

fn activates(event: &KeyDownEvent) -> bool {
    matches!(event.keystroke.key.as_str(), "enter" | "space")
}

fn row_focus(
    selector: &str,
    opens: bool,
    window: &mut Window,
    cx: &mut App,
) -> Option<minicode_ui::focus::ButtonFocus> {
    opens.then(|| focus::tab_stop(SharedString::from(format!("{selector}-focus")), window, cx))
}

struct ChildRow {
    row: AgentTreeRow,
    status: AgentRowStatus,
    priority: u8,
}

impl SessionOverview {
    pub(super) fn sync_tickers(&mut self, cx: &mut Context<Self>) {
        self.wake_agents(None, cx);
    }

    fn wake_agents(&mut self, wait: Option<Duration>, cx: &mut Context<Self>) {
        let hold = [self.agents.minicode.wake(), self.agents.builtin.wake()]
            .into_iter()
            .flatten()
            .min()
            .map(|at| Duration::from_millis((at - self.agents.now_ms(cx)).max(0) as u64));
        let wait = wait.into_iter().chain(hold).min();
        self.agents.wake = wait.map(|wait| {
            cx.spawn(async move |overview, cx| {
                cx.background_executor().timer(wait).await;
                let _gone = overview.update(cx, |overview, cx| {
                    overview.agents.advance_orders(cx);
                    overview.wake_agents(None, cx);
                    cx.notify();
                });
            })
        });
    }

    pub(super) fn render_agents(
        &mut self,
        view: &Entity<SessionView>,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let reduced = motion::still(cx).is_some();
        self.agents.advance_orders(cx);
        let now = self.agents.now_ms(cx);
        let (children, builtin, scope) = {
            let view = view.read(cx);
            let agents = view.agents();
            let children: Vec<ChildRow> = agents
                .children
                .iter()
                .rev()
                .map(|row| {
                    let below = agents.below(&row.id);
                    ChildRow {
                        status: overview_agent_status(row, &below),
                        priority: overview_agent_priority(row, &below),
                        row: row.clone(),
                    }
                })
                .collect();
            let mut builtin = view.builtin_runs().to_vec();
            builtin.reverse();
            (children, builtin, Scope::of(view.row_id()))
        };
        let mut child_rows = Vec::new();
        let mut child_priorities = Vec::new();
        let mut child_focused = false;
        for child in children {
            let ChildRow {
                row,
                status,
                priority,
            } = child;
            let selector = format!("overview-agent-{}", row.id);
            let focus = row_focus(&selector, !row.is_tombstone(), window, cx);
            child_focused |= focus.as_ref().is_some_and(|focus| focus.is_focused(window));
            let mut status = RowStatus::child(&status, &row);
            (status.state, status.word, status.finished) = minicode_ui::orb::hold::status(
                format!("overview-held-{}", row.id),
                status.state,
                (status.state, status.word, status.finished),
                window,
                cx,
            );
            let key = format!("session:{}", row.id);
            let opens = focus.is_some();
            let line = agent_line(
                AgentLine {
                    orb_selector: format!("overview-agent-orb-{}", row.id),
                    agent: row.id.clone(),
                    selector,
                    name: row.title.clone(),
                    status,
                    focus,
                },
                theme,
                window,
                cx,
            );
            let (row_id, keyed_id) = (scope.id(&row.id), scope.id(&row.id));
            let line = line.when(opens, |line| {
                line.on_click(cx.listener(move |overview, _: &ClickEvent, _, cx| {
                    overview.emit(SessionEvent::OpenSession(row_id.clone()), cx)
                }))
                .on_key_down(cx.listener(
                    move |overview, event: &KeyDownEvent, _, cx| {
                        if activates(event) {
                            overview.emit(SessionEvent::OpenSession(keyed_id.clone()), cx)
                        }
                    },
                ))
            });
            child_priorities.push((key, priority, row.created_at));
            child_rows.push(Some(line.into_any_element()));
        }
        let mut builtin_rows = Vec::new();
        let mut builtin_priorities = Vec::new();
        let mut builtin_focused = false;
        for run in builtin {
            let selector = format!("overview-subagent-{}", run.id);
            let focus = row_focus(&selector, run.spawning_block_id().is_some(), window, cx);
            builtin_focused |= focus.as_ref().is_some_and(|focus| focus.is_focused(window));
            let status = RowStatus::builtin(&run);
            let key = format!("builtin:{}", run.id);
            let opened = run.spawning_block_id().map(|block_id| OpenSubagent {
                block_id: block_id.to_owned(),
                agent_id: run.native.as_ref().map(|native| native.id.clone()),
                title: run.name.clone(),
            });
            let mut status = status;
            (status.state, status.word, status.finished) = minicode_ui::orb::hold::status(
                format!("overview-held-{}", run.id),
                status.state,
                (status.state, status.word, status.finished),
                window,
                cx,
            );
            let line = agent_line(
                AgentLine {
                    orb_selector: format!("overview-agent-orb-{}", run.id),
                    agent: run.native.as_ref().map_or_else(
                        || run.spawning_block_id().unwrap_or(&run.id).to_owned(),
                        |native| native.id.clone(),
                    ),
                    selector,
                    name: run.name.clone(),
                    status,
                    focus,
                },
                theme,
                window,
                cx,
            )
            .when_some(opened, |row, opened| {
                let keyed = opened.clone();
                row.on_click(cx.listener(move |overview, _: &ClickEvent, _, cx| {
                    overview.emit(SessionEvent::OpenSubagent(opened.clone()), cx)
                }))
                .on_key_down(cx.listener(
                    move |overview, event: &KeyDownEvent, _, cx| {
                        if activates(event) {
                            overview.emit(SessionEvent::OpenSubagent(keyed.clone()), cx)
                        }
                    },
                ))
            });
            builtin_priorities.push((
                key,
                builtin_priority(&run),
                run.started_at.unwrap_or_default(),
            ));
            builtin_rows.push(Some(line.into_any_element()));
        }
        let child_order =
            self.agents
                .minicode
                .order(&child_priorities, child_focused, reduced, now);
        let builtin_order =
            self.agents
                .builtin
                .order(&builtin_priorities, builtin_focused, reduced, now);
        self.agents.minicode.motion.order(
            &child_order
                .iter()
                .map(|&index| child_priorities[index].0.clone())
                .collect::<Vec<_>>(),
        );
        self.agents.builtin.motion.order(
            &builtin_order
                .iter()
                .map(|&index| builtin_priorities[index].0.clone())
                .collect::<Vec<_>>(),
        );
        self.wake_agents(None, cx);
        let child_rows = child_order
            .into_iter()
            .filter_map(|index| {
                child_rows[index].take().map(|row| {
                    self.agents
                        .minicode
                        .motion
                        .row(child_priorities[index].0.clone(), row)
                })
            })
            .collect::<Vec<_>>();
        let builtin_rows = builtin_order
            .into_iter()
            .filter_map(|index| {
                builtin_rows[index].take().map(|row| {
                    self.agents
                        .builtin
                        .motion
                        .row(builtin_priorities[index].0.clone(), row)
                })
            })
            .collect::<Vec<_>>();
        let has_children = !child_rows.is_empty();
        let has_builtin = !builtin_rows.is_empty();
        let list = |id: &'static str,
                    motion: ReorderMotion,
                    rows: Vec<AnyElement>,
                    cx: &mut Context<Self>| {
            motion.list(
                div()
                    .id(id)
                    .debug_selector(move || id.to_owned())
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .on_hover(cx.listener(move |overview, hovered: &bool, _, cx| {
                        let order = if id == "overview-agents-minicode" {
                            &mut overview.agents.minicode
                        } else {
                            &mut overview.agents.builtin
                        };
                        order.hovered = *hovered;
                        if !*hovered {
                            cx.notify();
                        }
                    }))
                    .children(rows),
            )
        };
        let heading = |text: &'static str, first: bool| {
            div()
                .px(px(8.))
                .pb(px(4.))
                .when(!first, |heading| heading.pt(px(8.)))
                .text_step(META_TEXT)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_faint)
                .child(text)
        };
        let motions = (
            self.agents.minicode.motion.clone(),
            self.agents.builtin.motion.clone(),
        );
        div()
            .flex()
            .flex_col()
            .when(has_children, |section| {
                section.child(heading("Minicode", true))
            })
            .child(list("overview-agents-minicode", motions.0, child_rows, cx))
            .when(has_builtin, |section| {
                section.child(heading("Built-in", !has_children))
            })
            .child(list("overview-agents-builtin", motions.1, builtin_rows, cx))
    }
}

#[cfg(test)]
mod clock_tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};

    #[test]
    fn agent_sections_follow_the_rail_priority_and_newest_first_within_each_status() {
        let rows: Vec<(String, u8, i64)> = vec![
            ("working-old".into(), AGENT_PRIORITY.working, 10),
            ("done-old".into(), AGENT_PRIORITY.done, 11),
            ("needs".into(), AGENT_PRIORITY.needs, 1),
            ("working-new".into(), AGENT_PRIORITY.working, 20),
            ("done-new".into(), AGENT_PRIORITY.done, 21),
        ];
        let entries = rows
            .iter()
            .map(|(id, priority, date)| OrderEntry {
                key: id.as_str(),
                pinned: false,
                updated_at: *date,
                priority: *priority,
            })
            .collect::<Vec<_>>();
        let expected = order_sessions_by_priority(&entries, &SessionPlaces::new(), 0);
        let mut order = HeldOrder::new();
        let actual = order.order(&rows, false, true, 0);
        assert_eq!(actual, expected);
        let ids = actual
            .iter()
            .map(|&index| rows[index].0.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            ids,
            [
                "needs",
                "working-new",
                "working-old",
                "done-new",
                "done-old"
            ]
        );
    }

    #[test]
    fn overview_orbs_draw_a_question_apart_from_an_approval_and_group_successful_endings() {
        use minicode_app_client::rules::agent_rows::{AgentRowOutcome, AgentStatusFields};
        use minicode_ui::orb::OrbState;
        let row = AgentTreeRow {
            id: "synthetic".into(),
            title: "Synthetic".into(),
            created_at: 0,
            parent_session_id: None,
            mascot: None,
            cwd: "/synthetic".into(),
            project_id: None,
            harness: None,
            fields: AgentStatusFields::default(),
        };
        for (status, state, word, finished) in [
            (
                AgentRowStatus::Running {
                    tag: Some("Editing".into()),
                },
                OrbState::Working,
                None,
                false,
            ),
            (
                AgentRowStatus::Sending {
                    label: "Sending…".into(),
                },
                OrbState::Sending,
                None,
                false,
            ),
            (
                AgentRowStatus::Background {
                    label: "2 background commands…".into(),
                    working: false,
                    tag: None,
                },
                OrbState::Background,
                None,
                false,
            ),
            (
                AgentRowStatus::Waiting {
                    label: "Waiting for approval…".into(),
                },
                OrbState::Attention,
                Some("Approval"),
                false,
            ),
            (
                AgentRowStatus::Waiting {
                    label: "Asking a question…".into(),
                },
                OrbState::Question,
                Some("Question"),
                false,
            ),
            (
                AgentRowStatus::Ended {
                    outcome: AgentRowOutcome::Failed,
                    label: "Failed".into(),
                    failed: true,
                },
                OrbState::Error,
                Some("Failed"),
                false,
            ),
            (
                AgentRowStatus::Ended {
                    outcome: AgentRowOutcome::Done,
                    label: "Done".into(),
                    failed: false,
                },
                OrbState::Idle,
                None,
                true,
            ),
            (
                AgentRowStatus::Ended {
                    outcome: AgentRowOutcome::Stopped,
                    label: "Stopped".into(),
                    failed: false,
                },
                OrbState::Idle,
                None,
                true,
            ),
        ] {
            let shown = RowStatus::child(&status, &row);
            assert_eq!(
                (shown.state, shown.word, shown.finished),
                (state, word, finished),
                "{status:?}"
            );
        }
    }

    #[test]
    fn vivid_status_words_the_working_sending_and_background_agent_rows_like_the_rail() {
        use super::rows::vivid_word;
        use minicode_ui::orb::OrbState;
        for (state, word) in [
            (OrbState::Working, Some("Working")),
            (OrbState::Sending, Some("Sending")),
            (OrbState::Background, Some("Background")),
            (OrbState::Attention, None),
            (OrbState::Error, None),
            (OrbState::Idle, None),
        ] {
            assert_eq!(vivid_word(state), word, "{state:?}");
        }
    }

    #[test]
    fn unavailable_native_helpers_are_finished_only_when_their_execution_ended() {
        use minicode_ui::orb::OrbState;
        for (execution, run_state, expected, finished) in [
            ("running", BuiltinRunState::Working, OrbState::Idle, false),
            ("settled", BuiltinRunState::Done, OrbState::Idle, true),
            ("failed", BuiltinRunState::Failed, OrbState::Error, false),
        ] {
            let native = serde_json::from_value(serde_json::json!({
                "id": "native", "name": "Helper", "sourceCallIds": [],
                "profile": "stop_only", "availability": "unaddressable",
                "execution": { "id": "execution", "state": execution }
            }))
            .expect("synthetic native helper");
            let run = BuiltinRun {
                id: "native".into(),
                name: "Helper".into(),
                brief: String::new(),
                model: None,
                mascot: "synthetic",
                state: run_state,
                status: WorkStatus {
                    key: "synthetic".into(),
                    label: "Editing".into(),
                    live: false,
                    wave: false,
                },
                tag: None,
                report: None,
                started_at: None,
                native: Some(native),
                block_id: None,
            };
            let status = RowStatus::builtin(&run);
            assert_eq!(
                (status.state, status.finished),
                (expected, finished),
                "{execution}"
            );
        }
    }

    #[test]
    fn a_native_helper_asking_a_question_draws_question_and_one_awaiting_approval_attention() {
        use minicode_ui::orb::OrbState;
        for (asks, expected, word) in [
            (vec!["question"], OrbState::Question, "Question"),
            (vec!["approval"], OrbState::Attention, "Approval"),
            (
                vec!["question", "approval"],
                OrbState::Attention,
                "Approval",
            ),
        ] {
            let interactions: Vec<_> = asks
                .iter()
                .map(|kind| {
                    serde_json::json!({ "requestId": format!("ask-{kind}"), "kind": kind,
                    "title": "Synthetic", "executionId": "execution", "questions": [] })
                })
                .collect();
            let native = serde_json::from_value(serde_json::json!({
                "id": "native", "name": "Helper", "sourceCallIds": [],
                "profile": "running_steer", "availability": "addressable",
                "execution": { "id": "execution", "state": "running" },
                "interactions": interactions
            }))
            .expect("synthetic native helper");
            let run = BuiltinRun {
                id: "native".into(),
                name: "Helper".into(),
                brief: String::new(),
                model: None,
                mascot: "synthetic",
                state: BuiltinRunState::Working,
                status: WorkStatus {
                    key: "synthetic".into(),
                    label: "Waiting".into(),
                    live: true,
                    wave: false,
                },
                tag: None,
                report: None,
                started_at: None,
                native: Some(native),
                block_id: None,
            };
            let status = RowStatus::builtin(&run);
            assert_eq!(
                (status.state, status.word),
                (expected, Some(word)),
                "{asks:?}"
            );
        }
    }

    #[gpui::test]
    fn held_agent_order_settles_on_executor_time_and_stops_waking(cx: &mut TestAppContext) {
        let overview = cx.new(SessionOverview::new);
        overview.update(cx, |overview, cx| {
            let mut held = HeldTicker::new(
                HashMap::from([("child".into(), 1)]),
                HeldTicker::always_held,
                0,
            );
            held.push(HashMap::from([("child".into(), 2)]), false, 0);
            overview.agents.minicode.held = Some(held);
            overview.wake_agents(None, cx);
        });
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
        overview.read_with(cx, |overview, _| {
            let held = overview
                .agents
                .minicode
                .held
                .as_ref()
                .expect("held priority");
            assert_eq!(held.frame().current["child"], 2);
            assert!(held.frame().previous.is_none());
            assert!(overview.agents.minicode.wake().is_none());
        });
    }
}
