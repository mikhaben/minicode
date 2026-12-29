use super::*;
use minicode_files::tree::FileTree;
use crate::settings::flow_tests::{Fixture, until};
use gpui::{Modifiers, MouseButton};

struct Surface {
    tree: Entity<FileTree>,
    composer: Entity<Composer>,
}

impl Render for Surface {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .w(px(1000.))
            .h(px(600.))
            .child(div().w(px(320.)).h_full().child(self.tree.clone()))
            .child(div().w(px(600.)).mt(px(300.)).child(self.composer.clone()))
    }
}

#[gpui::test]
fn a_remote_explorer_file_attaches_by_bytes_without_ever_becoming_a_local_path(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    let source = cx
        .update(|cx| fixture.machine.bridged("mock-remote", cx))
        .expect("an SSH machine");
    until(cx, "remote source connects", |cx| {
        matches!(
            source.status(cx),
            Some(minicode_connection::link::MachineStatus::Open { .. })
        )
    });
    let faults = fixture.faults();
    faults.send(
        serde_json::json!({ "action": "hold", "method": "files.readBytes", "env": "mock-remote" }),
    );
    let output = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sent = output.clone();
    let (surface, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let tree = cx.new(|cx| {
            let mut tree = FileTree::new(source.clone(), false, window, cx);
            tree.set_enabled(true, cx);
            tree.set_root("/home/demo/src/api-gateway", None, cx);
            tree
        });
        let composer = cx.new(|cx| Composer::new(None, false, fixture.machine.clone(), cx));
        cx.subscribe(
            &composer,
            move |_: &mut Surface, _, event: &ComposerEvent, _| {
                sent.borrow_mut().push(event.clone())
            },
        )
        .detach();
        Surface { tree, composer }
    });
    cx.simulate_resize(gpui::size(px(1000.), px(600.)));
    let tree = surface.read_with(cx, |surface, _| surface.tree.clone());
    until(cx, "remote Explorer loads", |cx| {
        tree.read(cx).lines().iter().any(|line| matches!(line, minicode_files::tree::Line::Entry { entry, .. } if entry.name == "README.md"))
    });
    minicode_launch::testing::render_frame(cx);
    let from = cx
        .debug_bounds("file-row-/home/demo/src/api-gateway/README.md")
        .expect("remote file")
        .center();
    let to = cx
        .debug_bounds("composer-drop")
        .expect("message drop target")
        .center();
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        from + gpui::point(px(20.), px(0.)),
        Some(MouseButton::Left),
        Modifiers::none(),
    );
    cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    let composer = surface.read_with(cx, |surface, _| surface.composer.clone());
    until(cx, "remote file attached", |cx| {
        !composer.read(cx).files.is_empty() || composer.read(cx).file_notice.is_some()
    });
    assert_eq!(
        composer.read_with(cx, |composer, _| composer.files.len()),
        1,
        "a remote Explorer file is supported, not refused"
    );
    assert!(composer.read_with(cx, |composer, _| composer.files[0].local_path().is_none()));
    cx.simulate_input("Review the remote README");
    cx.simulate_keystrokes("enter");
    until(cx, "the source read is waiting", |_| {
        !fixture.calls("files.readBytes").is_empty()
    });
    assert!(
        output.borrow().is_empty(),
        "Send waits for the source bytes"
    );
    assert!(fixture.calls("blobs.upload").is_empty());
    faults.send(serde_json::json!({ "action": "release", "method": "files.readBytes", "env": "mock-remote" }));
    until(cx, "the attachment is sent", |_| {
        output
            .borrow()
            .iter()
            .any(|event| matches!(event, ComposerEvent::Send { .. }))
    });
    let events = output.borrow();
    let (text, files) = events
        .iter()
        .find_map(|event| {
            if let ComposerEvent::Send {
                text, attachments, ..
            } = event
            {
                Some((text, attachments))
            } else {
                None
            }
        })
        .expect("send");
    assert_eq!(text, "Review the remote README");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].name, "README.md");
    assert!(files[0].blob_id.is_some());
    assert!(files[0].path.is_none());
    assert!(
        fixture
            .calls("files.readBytes")
            .iter()
            .any(|frame| frame["env"] == "mock-remote"
                && frame["params"]["path"] == "/home/demo/src/api-gateway/README.md")
    );
    assert_eq!(fixture.calls("files.readBytes").len(), 1);
    assert!(
        fixture
            .calls("blobs.upload")
            .iter()
            .all(|frame| frame.get("env").is_none())
    );
}

fn open_remote<'a>(
    fixture: &Fixture,
    cx: &'a mut TestAppContext,
) -> (Entity<Surface>, &'a mut VisualTestContext) {
    cx.update(minicode_ui::field::bind_keys);
    let source = cx
        .update(|cx| fixture.machine.bridged("mock-remote", cx))
        .expect("an SSH machine");
    until(cx, "remote source connects", |cx| {
        matches!(
            source.status(cx),
            Some(minicode_connection::link::MachineStatus::Open { .. })
        )
    });
    let (surface, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        Surface {
            tree: cx.new(|cx| {
                let mut tree = FileTree::new(source, false, window, cx);
                tree.set_enabled(true, cx);
                tree.set_root("/home/demo/src/api-gateway", None, cx);
                tree
            }),
            composer: cx.new(|cx| Composer::new(None, false, fixture.machine.clone(), cx)),
        }
    });
    cx.simulate_resize(gpui::size(px(1000.), px(600.)));
    let tree = surface.read_with(cx, |surface, _| surface.tree.clone());
    until(cx, "remote Explorer loads", |cx| {
        tree.read(cx).lines().iter().any(|line| matches!(line, minicode_files::tree::Line::Entry { entry, .. } if entry.name == "README.md"))
    });
    (surface, cx)
}

fn drag_file(cx: &mut VisualTestContext, path: &str) {
    minicode_launch::testing::render_frame(cx);
    let from = cx
        .debug_bounds(format!("file-row-{path}").leak())
        .expect("source file")
        .center();
    let to = cx
        .debug_bounds("composer-drop")
        .expect("drop target")
        .center();
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        from + gpui::point(px(20.), px(0.)),
        Some(MouseButton::Left),
        Modifiers::none(),
    );
    cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn a_remote_image_uses_the_source_bytes_for_preview_and_deduplicates_a_repeated_drop(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let (surface, cx) = open_remote(&fixture, cx);
    minicode_launch::testing::render_frame(cx);
    let folder = cx
        .debug_bounds("file-row-/home/demo/src/api-gateway/assets")
        .expect("assets directory")
        .center();
    cx.simulate_click(folder, Modifiers::none());
    let tree = surface.read_with(cx, |surface, _| surface.tree.clone());
    until(cx, "image row loads", |cx| {
        tree.read(cx).lines().iter().any(|line| matches!(line, minicode_files::tree::Line::Entry { entry, .. } if entry.name == "logo.png"))
    });
    drag_file(cx, "/home/demo/src/api-gateway/assets/logo.png");
    let composer = surface.read_with(cx, |surface, _| surface.composer.clone());
    until(cx, "remote image preview", |cx| {
        composer
            .read(cx)
            .files
            .first()
            .is_some_and(|file| file.photo.is_some())
    });
    composer.read_with(cx, |composer, _| {
        assert_eq!(composer.files.len(), 1);
        assert!(composer.files[0].local_path().is_none());
        assert_eq!(
            &composer.files[0].read().expect("retained bytes")[..8],
            &[137, 80, 78, 71, 13, 10, 26, 10]
        );
        assert_eq!(composer.files[0].size, 68);
    });
    assert_eq!(
        fixture.calls("files.readBytes").len(),
        1,
        "preview and intake share the source read"
    );
    drag_file(cx, "/home/demo/src/api-gateway/assets/logo.png");
    assert_eq!(
        composer.read_with(cx, |composer, _| composer.files.len()),
        1
    );
}

#[gpui::test]
fn a_remote_drop_refusal_removes_only_its_file_and_ignores_a_removed_files_late_completion(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let (surface, cx) = open_remote(&fixture, cx);
    let faults = fixture.faults();
    faults.send(serde_json::json!({ "action": "fail", "method": "files.readBytes", "env": "mock-remote", "times": 1,
        "error": crate::support::mock_fault::wire_error("bad_request", "Synthetic source read refusal") }));
    drag_file(cx, "/home/demo/src/api-gateway/README.md");
    let composer = surface.read_with(cx, |surface, _| surface.composer.clone());
    until(cx, "source failure shown", |cx| {
        composer.read(cx).file_notice.is_some()
    });
    composer.read_with(cx, |composer, _| {
        assert!(composer.files.is_empty());
        let notice = composer.file_notice.as_deref().expect("named failure");
        assert!(
            notice.contains("README.md") && notice.contains("Synthetic source read refusal"),
            "{notice}"
        );
    });
    faults.send(
        serde_json::json!({ "action": "hold", "method": "files.readBytes", "env": "mock-remote" }),
    );
    drag_file(cx, "/home/demo/src/api-gateway/README.md");
    until(cx, "second source read waits", |_| {
        fixture.calls("files.readBytes").len() == 2
    });
    let removed = composer.read_with(cx, |composer, _| composer.files[0].clone());
    minicode_launch::testing::render_frame(cx);
    let remove = cx
        .debug_bounds("composer-remove-README.md")
        .expect("remove pending file")
        .center();
    cx.simulate_click(remove, Modifiers::none());
    assert!(composer.read_with(cx, |composer, _| composer.files.is_empty()));
    cx.simulate_input("A new draft");
    faults.send(serde_json::json!({ "action": "release", "method": "files.readBytes", "env": "mock-remote" }));
    until(cx, "removed file finishes reading", |_| {
        removed.read().is_ok()
    });
    composer.read_with(cx, |composer, cx| {
        assert!(composer.files.is_empty());
        assert!(composer.file_notice.is_none());
        assert_eq!(composer.field.read(cx).text(), "A new draft");
    });
    assert!(fixture.calls("blobs.upload").is_empty());
}

struct QuestionSurface {
    tree: Entity<FileTree>,
    form: Entity<crate::question_form::QuestionForm>,
}

impl Render for QuestionSurface {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .w(px(1000.))
            .h(px(700.))
            .child(div().w(px(320.)).h_full().child(self.tree.clone()))
            .child(div().w(px(600.)).mt(px(180.)).child(self.form.clone()))
    }
}

#[gpui::test]
fn a_remote_explorer_drop_into_other_keeps_its_source_and_answer_destination(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let faults = fixture.faults();
    faults.send(
        serde_json::json!({ "action": "hold", "method": "files.readBytes", "env": "mock-remote" }),
    );
    cx.update(minicode_ui::field::bind_keys);
    let source = cx
        .update(|cx| fixture.machine.bridged("mock-remote", cx))
        .expect("an SSH machine");
    until(cx, "remote source connects", |cx| {
        matches!(
            source.status(cx),
            Some(minicode_connection::link::MachineStatus::Open { .. })
        )
    });
    let output = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let received = output.clone();
    let (surface, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let tree = cx.new(|cx| {
            let mut tree = FileTree::new(source, false, window, cx);
            tree.set_enabled(true, cx);
            tree.set_root("/home/demo/src/api-gateway", None, cx);
            tree
        });
        let form = cx.new(|cx| crate::question_form::QuestionForm::new(
            serde_json::from_value(serde_json::json!({
                "requestId": "remote-evidence", "title": "Evidence",
                "questions": [{ "id": "evidence", "prompt": "Attach evidence", "allowCustom": true, "multiSelect": false,
                    "options": [{ "id": "prepared", "label": "Prepared" }] }]
            })).expect("question"),
            minicode_ui::AnchorSlot::default(),
            minicode_ui::AnchorSlot::default(),
            cx,
        ));
        cx.subscribe(&form, move |_: &mut QuestionSurface, _, event: &crate::question_form::QuestionFormEvent, _| {
            if let crate::question_form::QuestionFormEvent::Answer(answer) = event {
                received.borrow_mut().push(answer.clone());
            }
        }).detach();
        QuestionSurface { tree, form }
    });
    cx.simulate_resize(gpui::size(px(1000.), px(700.)));
    cx.simulate_a11y_activation();
    let tree = surface.read_with(cx, |surface, _| surface.tree.clone());
    until(cx, "remote Explorer loads", |cx| {
        tree.read(cx).lines().iter().any(|line| matches!(line, minicode_files::tree::Line::Entry { entry, .. } if entry.name == "README.md"))
    });
    crate::settings::view::control_tests::click_role(cx, "Button", "Other");
    minicode_launch::testing::render_frame(cx);
    let from = cx
        .debug_bounds("file-row-/home/demo/src/api-gateway/README.md")
        .expect("remote file")
        .center();
    let to = cx
        .debug_bounds(crate::question_form::QUESTION_OTHER_FIELD)
        .expect("Other drop target")
        .center();
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        from + gpui::point(px(20.), px(0.)),
        Some(MouseButton::Left),
        Modifiers::none(),
    );
    cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    let form = surface.read_with(cx, |surface, _| surface.form.clone());
    until(cx, "Other holds the remote file", |cx| {
        form.read(cx).file_notice().is_some() || !fixture.calls("files.readBytes").is_empty()
    });
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("composer-file-README.md").is_some());
    cx.simulate_input("Remote evidence");
    assert_eq!(
        form.read_with(cx, |form, cx| form
            .other_answer()
            .read(cx)
            .text()
            .to_owned()),
        "Remote evidence",
        "dropping returns typing to Other"
    );
    let continue_at = cx
        .debug_bounds(crate::question_form::QUESTION_CONTINUE)
        .expect("Continue")
        .center();
    cx.simulate_click(continue_at, Modifiers::none());
    assert!(
        output.borrow().is_empty(),
        "Continue waits while Other is reading its source file"
    );
    faults.send(serde_json::json!({ "action": "release", "method": "files.readBytes", "env": "mock-remote" }));
    until(cx, "answer source bytes are ready", |cx| {
        form.read(cx)
            .pages()
            .files
            .values()
            .flatten()
            .all(|file| file.read().is_ok())
    });
    crate::settings::view::control_tests::click_role(cx, "Button", "Continue");
    let answers = output.borrow();
    assert_eq!(answers.len(), 1);
    let minicode_app_client::rules::questions::QuestionAnswer::Answered { files, .. } = &answers[0]
    else {
        panic!("answered")
    };
    let files = files.get("evidence").expect("the owning answer");
    assert_eq!(files.len(), 1);
    assert!(files[0].local_path().is_none());
    until(cx, "answer bytes are ready", |_| files[0].read().is_ok());
    assert!(
        files[0]
            .read()
            .expect("remote answer bytes")
            .starts_with(b"# api-gateway")
    );
    assert!(
        fixture
            .calls("files.readBytes")
            .iter()
            .all(|frame| frame["env"] == "mock-remote")
    );
}
