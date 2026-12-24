use super::*;
use std::{cell::RefCell, rc::Rc};

const HTML: &str = "__missing_subagent_action_map__.htm";

fn reported_file<'a>(
    cx: &'a mut gpui::TestAppContext,
    env: Option<&str>,
) -> (
    Entity<SubagentTab>,
    Rc<RefCell<Vec<bool>>>,
    tokio::runtime::Runtime,
    &'a mut gpui::VisualTestContext,
) {
    let mut value = host(json!([]));
    value.session.cwd = "/synthetic/w9-subagent-files".into();
    value.session.blocks = serde_json::from_value(json!([
        {"role":"user", "id":"u1", "text":"Read this", "turn":{"runId":"r1", "state":"settled"}},
        {"role":"tool", "id":"g1", "title":"Task: review", "kind":"task", "status":"completed", "detail":format!("`{HTML}`")}
    ])).expect("reported file fixture");
    let runtime = minicode_connection::runtime().expect("test runtime");
    let mut from = source(None, "g1");
    from.env = env.map(str::to_owned);
    let (tab, cx) = mounted(from, Some(value), &runtime, cx);
    cx.update(|window, _| window.activate_window());
    let seen = Rc::new(RefCell::new(Vec::new()));
    let events = seen.clone();
    cx.update(|_, cx| {
        cx.subscribe(&tab, move |_, event, _| {
            let opens_editor = match event {
                SubagentTabEvent::OpenFile(_) => true,
                SubagentTabEvent::FileActionFailed(failure) => {
                    assert_eq!(failure.path, format!("/synthetic/w9-subagent-files/{HTML}"));
                    assert!(failure.offers_copy_path);
                    false
                }
            };
            events.borrow_mut().push(opens_editor);
        })
        .detach()
    });
    cx.simulate_a11y_activation();
    minicode_launch::testing::render_frame(cx);
    (tab, seen, runtime, cx)
}

fn center(cx: &mut gpui::VisualTestContext) -> gpui::Point<gpui::Pixels> {
    minicode_launch::testing::render_frame(cx);
    let chip = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("frame")
        .measurements()
        .into_iter()
        .find(|node| node.control.role == "Link" && node.control.name == HTML)
        .expect("reported file link");
    let [x, y, width, height] = chip.bounds;
    gpui::point(px((x + width / 2.) as f32), px((y + height / 2.) as f32))
}

#[gpui::test]
fn a_subagent_html_reference_opens_in_app_preview_instead_of_launching_the_browser(
    cx: &mut gpui::TestAppContext,
) {
    let (_tab, seen, _runtime, cx) = reported_file(cx, None);
    let at = center(cx);
    cx.simulate_click(at, gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        *seen.borrow(),
        [true],
        "local HTML opens in the app's isolated preview instead of launching an external browser"
    );
}

#[gpui::test]
fn a_subagent_file_reference_has_the_same_copy_and_default_app_menu(cx: &mut gpui::TestAppContext) {
    let (_tab, seen, _runtime, cx) = reported_file(cx, None);
    let at = center(cx);
    cx.simulate_mouse_down(at, gpui::MouseButton::Right, gpui::Modifiers::none());
    minicode_launch::testing::render_frame(cx);
    let controls = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("file menu")
        .controls();
    for name in [
        "Open in Minicode",
        "Open in Default App",
        "Copy Path",
        "Copy Relative Path",
    ] {
        assert!(
            controls
                .iter()
                .any(|control| control.role == "MenuItem" && control.name == name),
            "file menu offers {name}"
        );
    }
    assert!(seen.borrow().is_empty());
}

#[gpui::test]
fn a_remote_subagent_html_reference_uses_the_editor_and_never_offers_local_os_actions(
    cx: &mut gpui::TestAppContext,
) {
    let (_tab, seen, _runtime, cx) = reported_file(cx, Some("remote"));
    let at = center(cx);
    cx.simulate_click(at, gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        *seen.borrow(),
        [true],
        "remote HTML stays on the owning machine's editor path"
    );
    cx.simulate_mouse_down(at, gpui::MouseButton::Right, gpui::Modifiers::none());
    minicode_launch::testing::render_frame(cx);
    let controls = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("menu")
        .controls();
    assert!(
        controls
            .iter()
            .any(|control| control.role == "MenuItem" && control.name == "Copy Path")
    );
    for name in [
        "Open in Default App",
        crate::files::file_actions::REVEAL_LABEL,
    ] {
        assert!(
            !controls.iter().any(|control| control.name == name),
            "remote references never offer {name}"
        );
    }
}
