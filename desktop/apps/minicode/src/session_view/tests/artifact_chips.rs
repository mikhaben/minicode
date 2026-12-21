use super::*;
use crate::overview::Section;

fn with_icon_worker(opened: &mut Opened) {
    opened.view.update(opened.cx, |view, cx| {
        view.set_agent_listing(
            AgentListing {
                paths: HashMap::from([("p".to_owned(), "/work/atlas".to_owned())]),
                ..AgentListing::default()
            },
            cx,
        );
        let watched = serde_json::from_value(json!([{
            "sessionId": "icon", "relation": "child", "reports": true,
            "row": { "projectId": "p", "title": "Icon worker", "status": "idle",
                     "needsInput": false, "createdAt": 1, "parentSessionId": "s-1" }
        }]))
        .expect("watched agents");
        view.take_agent_feeds(Some(watched), None, cx);
    });
}

#[gpui::test]
fn a_child_agent_artifact_carries_a_chip_that_opens_the_agent_and_an_own_artifact_carries_none(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    opened.cx.simulate_a11y_activation();
    with_icon_worker(&mut opened);
    opened.view.update(opened.cx, |view, cx| {
        view.artifacts = serde_json::from_value(json!([
            { "id": "child-art", "kind": "html", "title": "App icon preview", "sessionId": "icon",
              "createdAt": 0, "updatedAt": 0 },
            { "id": "own-art", "kind": "document", "title": "Plan", "sessionId": "s-1",
              "createdAt": 0, "updatedAt": 0 }
        ]))
        .expect("artifact summaries");
        cx.notify();
    });
    open_overview(&mut opened);
    opened.overview.update(opened.cx, |overview, cx| {
        overview.show_section(Section::Artifacts, cx)
    });
    settle(opened.cx);
    assert!(
        opened
            .cx
            .debug_bounds("overview-producer-own-art")
            .is_none()
    );
    let names: Vec<String> = opened.cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("accessibility tree")
            .controls()
            .into_iter()
            .map(|control| control.name)
            .collect()
    });
    assert!(
        names.iter().any(|name| name == "Open Icon worker"),
        "{names:?}"
    );
    let before = opened.events.borrow().len();
    click(opened.cx, "overview-producer-child-art");
    let events = opened.events.borrow();
    assert!(
        events[before..].contains(&SessionEvent::OpenSession("icon".into())),
        "{events:?}"
    );
    assert!(
        !events[before..]
            .iter()
            .any(|event| matches!(event, SessionEvent::OpenArtifact(_))),
        "the chip opens the agent, not the artifact: {events:?}"
    );
}
