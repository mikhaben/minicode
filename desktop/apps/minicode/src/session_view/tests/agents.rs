use super::*;

fn watched_row(parent: &str, created_at: i64, extra: serde_json::Value) -> serde_json::Value {
    let mut row = json!({
        "projectId": "p", "title": "agent", "status": "idle", "needsInput": false,
        "createdAt": created_at, "parentSessionId": parent
    });
    row.as_object_mut()
        .expect("object")
        .extend(extra.as_object().expect("extra").clone());
    row
}

fn child(id: &str, created_at: i64, extra: serde_json::Value) -> serde_json::Value {
    json!({
        "sessionId": id, "relation": "child", "reports": true,
        "row": watched_row("s-1", created_at, extra)
    })
}

#[gpui::test]
fn agents_waiting_on_the_user_lead_and_a_click_opens_the_agent(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.view.update(opened.cx, |view, cx| {
        view.set_agent_listing(
            AgentListing {
                paths: HashMap::from([("p".to_owned(), "/work/atlas".to_owned())]),
                ..AgentListing::default()
            },
            cx,
        );
        let watched = serde_json::from_value(json!([
            child("asking", 1, json!({ "needsInput": true })),
            child("quiet", 2, json!({})),
            child("busy", 3, json!({ "status": "running" })),
            { "sessionId": "gone", "relation": "child", "reports": false,
              "tombstone": { "title": "Deleted agent", "createdAt": 0, "deletedAt": 5,
                             "deletedBy": { "kind": "user" }, "affected": 0 } }
        ]))
        .expect("watched sessions");
        view.take_agent_feeds(Some(watched), None, cx);
    });
    open_overview(&mut opened);
    let top = |cx: &mut gpui::VisualTestContext, id: &str| {
        cx.debug_bounds(format!("overview-agent-{id}").leak())
            .unwrap_or_else(|| panic!("{id} is listed"))
            .top()
    };
    let (asking, busy, quiet) = (
        top(opened.cx, "asking"),
        top(opened.cx, "busy"),
        top(opened.cx, "quiet"),
    );
    assert!(
        asking < busy && busy < quiet,
        "{asking:?} {busy:?} {quiet:?}"
    );
    let before = opened.events.borrow().len();
    click(opened.cx, "overview-agent-gone");
    assert_eq!(
        opened.events.borrow().len(),
        before,
        "a deleted agent's row lists it without opening anything"
    );
    opened.view.update(opened.cx, |view, cx| {
        let active = serde_json::from_value(json!([{
            "id": "deep", "revision": 1,
            "row": watched_row("quiet", 4, json!({ "needsInput": true }))
        }]))
        .expect("active sessions");
        view.take_agent_feeds(None, Some(active), cx);
    });
    let redraw = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    };
    redraw(opened.cx);
    assert!(
        top(opened.cx, "busy") < top(opened.cx, "quiet"),
        "rows hold their order while the pointer is over the list"
    );
    opened
        .cx
        .simulate_mouse_move(gpui::point(px(1.), px(1.)), None, gpui::Modifiers::none());
    redraw(opened.cx);
    let (busy, quiet) = (top(opened.cx, "busy"), top(opened.cx, "quiet"));
    assert!(
        quiet < busy,
        "a sub-agent waiting on the user lifts its parent"
    );
    click(opened.cx, "overview-tab-objectives");
    assert!(
        opened
            .cx
            .debug_bounds("overview-tab-running-agents")
            .is_some(),
        "the folded Agents tab leads with how many run"
    );
    click(opened.cx, "overview-tab-agents");
    click(opened.cx, "overview-agent-asking");
    assert!(matches!(
        opened.events.borrow().last(),
        Some(SessionEvent::OpenSession(id)) if id == "asking"
    ));
}

fn two_agents(cx: &mut gpui::TestAppContext) -> Opened<'_> {
    let mut opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.set_agent_listing(
            AgentListing {
                paths: HashMap::from([("p".to_owned(), "/work/atlas".to_owned())]),
                ..AgentListing::default()
            },
            cx,
        );
        let watched = serde_json::from_value(json!([
            child("quiet", 2, json!({ "title": "Quiet" })),
            child("busy", 3, json!({ "title": "Busy", "status": "running" })),
        ]))
        .expect("watched sessions");
        view.take_agent_feeds(Some(watched), None, cx);
    });
    open_overview(&mut opened);
    opened
}

fn agent_top(cx: &mut gpui::VisualTestContext, id: &str) -> gpui::Pixels {
    cx.debug_bounds(format!("overview-agent-{id}").leak())
        .unwrap_or_else(|| panic!("{id} is listed"))
        .top()
}

fn redraw(cx: &mut gpui::VisualTestContext) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

fn quiet_starts_waiting_on_the_user(opened: &mut Opened) {
    opened
        .cx
        .simulate_mouse_move(gpui::point(px(1.), px(1.)), None, gpui::Modifiers::none());
    opened
        .cx
        .executor()
        .advance_clock(std::time::Duration::from_millis(
            minicode_app_client::rules::held_ticker::WORK_HOLD_MS as u64,
        ));
    opened.view.update(opened.cx, |view, cx| {
        let active = serde_json::from_value(json!([{
            "id": "deep", "revision": 1,
            "row": watched_row("quiet", 4, json!({ "needsInput": true }))
        }]))
        .expect("active sessions");
        view.take_agent_feeds(None, Some(active), cx);
    });
    redraw(opened.cx);
    opened
        .cx
        .executor()
        .advance_clock(minicode_ui::reorder::REORDER);
    redraw(opened.cx);
}

fn tab_to_agent(cx: &mut gpui::VisualTestContext, id: &str) {
    let ring = format!("overview-agent-{id}-ring").leak();
    cx.simulate_keystrokes("shift");
    for _ in 0..24 {
        redraw(cx);
        if cx.debug_bounds(ring).is_some() {
            return;
        }
        cx.update(|window, cx| window.focus_next(cx));
    }
    panic!("Tab never reaches {id}'s row");
}

#[gpui::test]
fn a_focused_agent_row_holds_the_order_and_released_rows_slide_into_place(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = two_agents(cx);
    let (busy, quiet) = (agent_top(opened.cx, "busy"), agent_top(opened.cx, "quiet"));
    assert!(busy < quiet, "{busy:?} {quiet:?}");
    tab_to_agent(opened.cx, "busy");
    quiet_starts_waiting_on_the_user(&mut opened);
    assert_eq!(
        (agent_top(opened.cx, "busy"), agent_top(opened.cx, "quiet")),
        (busy, quiet),
        "a focused row holds the list's order"
    );

    opened.cx.update(|window, cx| window.blur(cx));
    redraw(opened.cx);
    assert_eq!(
        (agent_top(opened.cx, "busy"), agent_top(opened.cx, "quiet")),
        (busy, quiet),
        "released rows start their slide from where they were drawn"
    );
    opened
        .cx
        .executor()
        .advance_clock(minicode_ui::reorder::REORDER);
    redraw(opened.cx);
    assert_eq!(
        (agent_top(opened.cx, "quiet"), agent_top(opened.cx, "busy")),
        (busy, quiet),
        "a sub-agent waiting on the user lifts its parent once the slide ends"
    );
}

fn agent_row_names(cx: &mut gpui::VisualTestContext) -> Vec<String> {
    cx.simulate_a11y_activation();
    redraw(cx);
    let overview = cx
        .debug_bounds("overview-agent-busy")
        .expect("the overview lists the busy agent")
        .left();
    let mut names: Vec<String> = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("the reader tree")
        .measurements()
        .into_iter()
        .filter(|measured| measured.bounds[0] >= f64::from(f32::from(overview)))
        .map(|measured| measured.control)
        .filter(|control| control.role == "Button")
        .map(|control| control.name)
        .filter(|name| name.starts_with("Busy") || name.starts_with("Quiet"))
        .collect();
    names.sort();
    names
}

#[gpui::test]
fn an_agent_row_is_named_by_its_title_without_activity_words(cx: &mut gpui::TestAppContext) {
    let opened = two_agents(cx);
    assert_eq!(
        agent_row_names(opened.cx),
        ["Busy", "Quiet"],
        "working and idle rows have no activity words"
    );
}

#[gpui::test]
fn an_agent_whose_turn_ended_with_background_work_keeps_the_overview_pill_working(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.set_agent_listing(
            AgentListing {
                paths: HashMap::from([("p".to_owned(), "/work/atlas".to_owned())]),
                ..AgentListing::default()
            },
            cx,
        );
        let watched = serde_json::from_value(json!([
            child("settled", 1, json!({})),
            child("background", 2, json!({ "backgroundTasks": 1 })),
        ]))
        .expect("watched sessions");
        view.take_agent_feeds(Some(watched), None, cx);
        assert_eq!(SessionOverview::active(view, cx).agents.total(), 1);
    });
}

#[gpui::test]
fn clicking_an_agent_row_opens_it_without_taking_focus_or_holding_the_list(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = two_agents(cx);
    let (busy, quiet) = (agent_top(opened.cx, "busy"), agent_top(opened.cx, "quiet"));
    let focused = opened.cx.update(|window, cx| window.focused(cx));
    click(opened.cx, "overview-agent-busy");
    assert!(matches!(
        opened.events.borrow().last(),
        Some(SessionEvent::OpenSession(id)) if id == "busy"
    ));
    assert!(
        opened.cx.update(|window, cx| window.focused(cx)) == focused,
        "a click leaves focus where it was, as WebKit's buttons do"
    );
    quiet_starts_waiting_on_the_user(&mut opened);
    opened
        .cx
        .executor()
        .advance_clock(minicode_ui::reorder::REORDER);
    redraw(opened.cx);
    assert_eq!(
        (agent_top(opened.cx, "quiet"), agent_top(opened.cx, "busy")),
        (busy, quiet),
        "a clicked row does not hold the list's order"
    );
}

#[gpui::test]
fn overview_pill_and_tab_show_8_with_breakdown_tooltip_and_keep_idle_total(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_a11y_activation();
    let mut mixed = vec![child("run-0", 1, json!({ "status": "running" }))];
    for index in 0..7 {
        mixed.push(child(
            &format!("bg-{index}"),
            2 + index,
            json!({ "backgroundTasks": 1 }),
        ));
    }
    opened.view.update(opened.cx, |view, cx| {
        view.set_agent_listing(
            AgentListing {
                paths: HashMap::from([("p".to_owned(), "/work/atlas".to_owned())]),
                ..AgentListing::default()
            },
            cx,
        );
        let watched = serde_json::from_value(json!(mixed)).expect("watched sessions");
        view.take_agent_feeds(Some(watched), None, cx);
        assert_eq!(SessionOverview::active(view, cx).agents.total(), 8);
        assert_eq!(
            SessionOverview::active(view, cx).agents,
            minicode_app_client::rules::agent_tree::ActiveAgentCounts {
                running: 1,
                sending: 0,
                background: 7,
            }
        );
    });
    redraw(opened.cx);
    let pill = opened
        .cx
        .debug_bounds("overview-toggle")
        .expect("live overview pill");
    opened
        .cx
        .simulate_mouse_move(pill.center(), None, gpui::Modifiers::none());
    redraw(opened.cx);
    opened
        .cx
        .executor()
        .advance_clock(std::time::Duration::from_millis(600));
    redraw(opened.cx);
    assert!(
        opened
            .cx
            .debug_bounds("tooltip Show overview \u{b7} 1 running \u{b7} 7 background")
            .is_some(),
        "hovering the live overview pill shows the running/background breakdown"
    );

    open_overview(&mut opened);
    click(opened.cx, "overview-tab-objectives");
    redraw(opened.cx);
    let tab = opened
        .cx
        .debug_bounds("overview-tab-agents")
        .expect("folded agents tab");
    opened
        .cx
        .simulate_mouse_move(tab.center(), None, gpui::Modifiers::none());
    redraw(opened.cx);
    opened
        .cx
        .executor()
        .advance_clock(std::time::Duration::from_millis(600));
    redraw(opened.cx);
    assert!(
        opened
            .cx
            .debug_bounds("tooltip Agents \u{b7} 1 running \u{b7} 7 background")
            .is_some(),
        "hovering the folded Agents tab shows the breakdown"
    );

    let settled: Vec<serde_json::Value> = (0..8)
        .map(|index| child(&format!("done-{index}"), 1 + index, json!({})))
        .collect();
    opened.view.update(opened.cx, |view, cx| {
        let watched = serde_json::from_value(json!(settled)).expect("settled watched");
        view.take_agent_feeds(Some(watched), None, cx);
        assert_eq!(SessionOverview::active(view, cx).agents.total(), 0);
        assert_eq!(SessionOverview::counts(view, cx).agents, 8);
    });
    click(opened.cx, "overview-close");
    redraw(opened.cx);
    opened
        .cx
        .simulate_mouse_move(gpui::point(px(1.), px(1.)), None, gpui::Modifiers::none());
    redraw(opened.cx);
    let idle_pill = opened
        .cx
        .debug_bounds("overview-toggle")
        .expect("idle overview pill");
    opened
        .cx
        .simulate_mouse_move(idle_pill.center(), None, gpui::Modifiers::none());
    redraw(opened.cx);
    opened
        .cx
        .executor()
        .advance_clock(std::time::Duration::from_millis(600));
    redraw(opened.cx);
    assert!(
        opened.cx.debug_bounds("tooltip Show overview").is_some(),
        "idle overview keeps its plain tooltip and total count"
    );
}

#[gpui::test]
fn overview_and_burst_pending_reports_handle_1000_accumulated_children(
    cx: &mut gpui::TestAppContext,
) {
    use minicode_connection::minicode_protocol::sessions::{AgentMessage, QueueStatus};
    let mut opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_a11y_activation();
    let watched: Vec<serde_json::Value> = (0..1000)
        .map(|index| {
            let extra = match index {
                0 => json!({ "status": "running" }),
                1..=7 => json!({ "backgroundTasks": 1 }),
                8 => json!({ "sending": true }),
                9 => json!({ "status": "running", "needsInput": true }),
                _ => json!({}),
            };
            child(&format!("worker-{index}"), index + 1, extra)
        })
        .collect();
    let burst: Vec<AgentMessage> = (0..40)
        .map(|index| {
            serde_json::from_value(json!({
                "version": 1,
                "kind": "notice",
                "coordination": "finding",
                "deliveryId": format!("burst-passive-{}", index / 2),
                "policy": "passive",
                "from": format!("worker-{}", index / 2),
                "to": "s-1",
                "body": format!("Burst finding {}", index / 2)
            }))
            .expect("burst passive finding")
        })
        .collect();
    opened.view.update(opened.cx, |view, cx| {
        view.set_agent_listing(
            AgentListing {
                paths: HashMap::from([("p".to_owned(), "/work/atlas".to_owned())]),
                ..AgentListing::default()
            },
            cx,
        );
        view.take_agent_feeds(
            Some(serde_json::from_value(json!(watched)).expect("1000 watched children")),
            None,
            cx,
        );
        view.step(snapshot(json!([])), cx);
        view.stage_agent_delivery(
            |host| {
                host.session.blocks.clear();
                host.session.queued_messages.clear();
                host.session.busy = false;
                host.session.queue_status = Some(QueueStatus::Paused);
                host.session.pending_agent_messages = burst;
            },
            cx,
        );
        assert_eq!(SessionOverview::counts(view, cx).agents, 1000);
        assert_eq!(
            SessionOverview::active(view, cx).agents,
            minicode_app_client::rules::agent_tree::ActiveAgentCounts {
                running: 1,
                sending: 1,
                background: 7,
            }
        );
        assert_eq!(SessionOverview::active(view, cx).agents.total(), 9);
    });
    redraw(opened.cx);
    let controls = opened
        .cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("a11y tree")
        .controls();
    assert_eq!(
        controls
            .iter()
            .filter(|c| c.role == "Status" && c.name == "Passive \u{b7} next turn")
            .count(),
        4,
        "20 waiting agents show four bubbles"
    );
    assert!(
        controls
            .iter()
            .any(|c| c.role == "Button" && c.name == "16 more agents"),
        "40 duplicate-paired burst deliveries deduplicate to 20 agents"
    );

    open_overview(&mut opened);
    assert!(opened.cx.debug_bounds("overview-agents-minicode").is_some());
    let waiting_top = agent_top(opened.cx, "worker-9");
    let running_top = agent_top(opened.cx, "worker-0");
    assert!(
        waiting_top < running_top,
        "waiting child stays ahead of running child in 1k Overview"
    );
    click(opened.cx, "overview-agent-worker-0");
    assert!(matches!(
        opened.events.borrow().last(),
        Some(SessionEvent::OpenSession(id)) if id == "worker-0"
    ));
    click(opened.cx, "overview-tab-objectives");
    assert!(
        opened
            .cx
            .debug_bounds("overview-tab-running-agents")
            .is_some()
    );
    click(opened.cx, "overview-tab-agents");
    click(opened.cx, "overview-close");
    redraw(opened.cx);
    assert!(opened.cx.debug_bounds("session-overview").is_none());

    let settled: Vec<serde_json::Value> = (0..1000)
        .map(|index| child(&format!("worker-{index}"), index + 1, json!({})))
        .collect();
    opened.view.update(opened.cx, |view, cx| {
        view.take_agent_feeds(
            Some(serde_json::from_value(json!(settled)).expect("1000 settled children")),
            None,
            cx,
        );
        assert_eq!(SessionOverview::counts(view, cx).agents, 1000);
        assert_eq!(SessionOverview::active(view, cx).agents.total(), 0);
    });
}

#[gpui::test]
fn a_paused_queue_has_one_discard_beside_the_uncertain_deliverys_own(
    cx: &mut gpui::TestAppContext,
) {
    use minicode_connection::minicode_protocol::sessions::{QueueStatus, QueuedMessage};
    let opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_a11y_activation();
    let report = |index: usize| {
        json!({
            "version": 1,
            "kind": "report",
            "from": format!("worker-{index}"),
            "to": "s-1",
            "body": format!("Report {index}"),
            "deliveryId": format!("report-{index}")
        })
    };
    let single: QueuedMessage = serde_json::from_value(json!({
        "id": "q-one",
        "text": "raw",
        "agentMessages": [report(1)]
    }))
    .expect("single queued report");
    let triple: QueuedMessage = serde_json::from_value(json!({
        "id": "q-three",
        "text": "raw",
        "agentMessages": [report(10), report(11), report(12)]
    }))
    .expect("grouped queued reports");
    let large_reports: Vec<_> = (100..350).map(report).collect();
    let large: QueuedMessage = serde_json::from_value(json!({
        "id": "q-large",
        "text": "raw",
        "agentMessages": large_reports
    }))
    .expect("large grouped queued reports");
    opened.view.update(opened.cx, |view, cx| {
        view.step(snapshot(json!([])), cx);
        view.stage_agent_delivery(
            |host| {
                host.session.blocks.clear();
                host.session.busy = false;
                host.session.queue_status = Some(QueueStatus::Paused);
                host.session.queued_messages = vec![single, triple, large];
                host.session.uncertain_queue_ids = vec!["q-large".into()];
            },
            cx,
        );
    });
    redraw(opened.cx);
    let buttons: Vec<String> = opened
        .cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("a11y tree")
        .controls()
        .into_iter()
        .filter(|control| control.role == "Button")
        .map(|control| control.name)
        .collect();
    let mut discards: Vec<&str> = buttons
        .iter()
        .map(String::as_str)
        .filter(|name| name.starts_with("Discard"))
        .collect();
    discards.sort_unstable();
    assert_eq!(
        discards,
        ["Discard all 250", "Discard all 4"],
        "the paused queue has one control and the uncertain delivery its own"
    );
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen capture of consistent sidebar/overview 8 counts and passive delivery label"]
fn capture_consistent_agent_counts_and_passive_delivery() {
    use crate::listing::{Clock, Narrowing, View, listing};
    use crate::rail::{Card, indicator};
    use crate::scope::MachineScope;
    use crate::session_view::scroll_perf_tests::bench;
    use crate::sessions::{ProjectRef, SessionList};
    use minicode_app_client::rules::navigator::{NavigatorBucket, SessionSort};
    use minicode_app_client::rules::session_filters::SessionSidebarFilters;
    use minicode_connection::minicode_protocol::sessions::{
        AgentMessage, HostSession, SessionSync,
    };
    use minicode_ui::{OrbFamily, theme};

    struct SideBySide {
        card: Card,
        view: Entity<SessionView>,
    }

    impl Render for SideBySide {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let look = *theme(cx);
            div()
                .size_full()
                .flex()
                .bg(look.bg)
                .child(
                    div()
                        .w(px(280.))
                        .h_full()
                        .bg(look.surface_raise)
                        .border_r_1()
                        .border_color(look.stroke_separator)
                        .p(px(12.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .rounded(minicode_theme::RADIUS_DESKTOP.sm)
                                .bg(look.fill_selected)
                                .px(px(10.))
                                .py(px(8.))
                                .child(
                                    div()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(look.text)
                                        .child(self.card.title.clone()),
                                )
                                .child(indicator(
                                    self.card.id.clone(),
                                    &self.card,
                                    true,
                                    OrbFamily::Matrix,
                                    &look,
                                )),
                        ),
                )
                .child(div().flex_1().min_w_0().h_full().child(self.view.clone()))
        }
    }

    let out = std::env::var_os("COUNTS_CAPTURE_OUT").map(std::path::PathBuf::from);
    let runtime = minicode_connection::runtime().expect("isolated runtime");
    let data = tempfile::tempdir().expect("isolated preferences");
    let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
    capture.app().update(|cx| {
        crate::settings::runtime::init(data.path(), cx);
        minicode_ui::screenshot::enter_capture_mode(cx);
        minicode_ui::locator::start_locating(cx);
    });

    let mut list = SessionList::new(vec![ProjectRef {
        id: "p".into(),
        cwd: "/synthetic/pew-paw".into(),
        listed: true,
        look: Default::default(),
    }]);
    let mut rows = vec![
        json!({
            "id": "pew-paw", "projectId": "p", "revision": 1, "status": "idle",
            "createdAt": 1, "updatedAt": 100, "title": "Pew-Paw Fixes",
            "harness": "claude", "cwd": "/synthetic/pew-paw",
            "model": "", "runtimeMode": "supervised"
        }),
        json!({
            "id": "worker-run", "projectId": "p", "revision": 1, "status": "running",
            "parentSessionId": "pew-paw", "createdAt": 2, "updatedAt": 101,
            "title": "Paw · opus-r", "harness": "claude", "cwd": "/synthetic/pew-paw",
            "model": "", "runtimeMode": "supervised"
        }),
    ];
    for index in 0..7 {
        rows.push(json!({
            "id": format!("worker-bg-{index}"), "projectId": "p", "revision": 1,
            "status": "idle", "backgroundTasks": 1, "parentSessionId": "pew-paw",
            "createdAt": 3 + index, "updatedAt": 102 + index,
            "title": format!("Paw · worker-{index}"), "harness": "claude",
            "cwd": "/synthetic/pew-paw", "model": "", "runtimeMode": "supervised"
        }));
    }
    list.apply_snapshot("p", serde_json::from_value(json!(rows)).expect("rows"))
        .expect("snapshot");
    let filters = SessionSidebarFilters::default();
    let clock = Clock::system();
    let listed = listing(
        &list,
        View {
            bucket: NavigatorBucket::All,
            narrow: Narrowing {
                filters: &filters,
                sort: SessionSort::Priority,
            },
            project: None,
            project_order: &[],
            loading: &[],
            machine: &MachineScope::All,
            active: Some("pew-paw"),
            held: &Default::default(),
            working: &Default::default(),
            live_limits: &HashMap::new(),
            now: 200,
            clock: &clock,
        },
    );
    let card = listed
        .sections
        .into_iter()
        .flat_map(|section| section.cards)
        .find(|card| card.id == "pew-paw")
        .expect("listed pew-paw card");
    assert_eq!(card.agents, 8);
    assert_eq!(
        card.agent_counts.breakdown().as_deref(),
        Some("1 running \u{b7} 7 background")
    );

    let machines = capture.app().new(|_| {
        minicode_connection::machines::Machines::new(
            runtime.handle().clone(),
            crate::app::client_options(),
        )
    });
    let window = capture
        .app()
        .open_window(gpui::size(px(960.), px(420.)), |_, cx| {
            let machine = Machine {
                machines,
                id: minicode_connection::machines::MachineId("synthetic".into()),
            };
            let composer = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
            let view = cx.new(|cx| {
                let mut view = SessionView::new(
                    DraftKey {
                        environment_id: "synthetic".into(),
                        session_id: "s-1".into(),
                    },
                    "s-1".into(),
                    composer,
                    machine,
                    Rc::new(Clock::system()),
                    cx,
                );
                let host: HostSession = serde_json::from_value(json!({
                    "projectId": "p", "app": "minicode", "revision": 1, "status": "idle",
                    "createdAt": 0, "updatedAt": 1,
                    "session": {
                        "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
                        "runtimeMode": "supervised", "title": "Pew-Paw Fixes",
                        "cwd": "/work/atlas", "busy": false,
                        "blocks": [],
                        "pendingAgentMessages": [
                            serde_json::from_value::<AgentMessage>(json!({
                                "version": 1, "kind": "notice", "coordination": "finding",
                                "deliveryId": "passive-1", "policy": "passive",
                                "from": "worker-1", "to": "s-1",
                                "body": "FYI: sprite bounds verified on M5."
                            })).expect("passive")
                        ]
                    }
                }))
                .expect("host session");
                view.set_senders(
                    HashMap::from([(
                        "worker-1".into(),
                        crate::transcript::AgentSender {
                            title: "Paw · wizard".into(),
                            harness: "claude".parse().expect("harness"),
                            row_id: "worker-1".into(),
                            running: false,
                        },
                    )]),
                    cx,
                );
                view.step(
                    Ok(Step::Snapshot {
                        data: SessionSync::Snapshot {
                            value: host,
                            window: None,
                        },
                        cursor: "capture".into(),
                    }),
                    cx,
                );
                view.set_agent_listing(
                    AgentListing {
                        paths: HashMap::from([("p".to_owned(), "/work/atlas".to_owned())]),
                        ..AgentListing::default()
                    },
                    cx,
                );
                let mut watched = vec![child("run-0", 1, json!({ "status": "running" }))];
                for index in 0..7 {
                    watched.push(child(
                        &format!("bg-{index}"),
                        2 + index,
                        json!({ "backgroundTasks": 1 }),
                    ));
                }
                view.take_agent_feeds(
                    Some(serde_json::from_value(json!(watched)).expect("watched")),
                    None,
                    cx,
                );
                view
            });
            cx.new(|_| SideBySide { card, view })
        })
        .expect("off-screen side-by-side view");
    bench::settle(&mut capture, window.into());
    let image = capture
        .app()
        .capture_screenshot(window.into())
        .expect("side-by-side capture");
    if let Some(dir) = out {
        std::fs::create_dir_all(&dir).expect("capture folder");
        image
            .save(dir.join("consistent-8-and-passive-label.png"))
            .expect("save side-by-side capture");
    }
}
