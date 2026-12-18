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
        opened.cx.debug_bounds("overview-tab-running").is_some(),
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
        assert_eq!(SessionOverview::running(view), 1);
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
