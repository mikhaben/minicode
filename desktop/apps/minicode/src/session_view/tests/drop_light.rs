use std::path::PathBuf;
use std::time::Duration;

use gpui::{ExternalPaths, FileDropEvent, Point, VisualTestContext, point, px};

use super::*;
use crate::question_form::{QUESTION_OTHER_FIELD, QuestionForm};
use minicode_ui::drop_light::{Aim, Stage};

fn conversation() -> serde_json::Value {
    json!([
        { "role": "user", "id": "u1", "text": "Is the pricing fix up?",
          "turn": { "runId": "r1", "state": "settled" } },
        { "role": "assistant", "id": "a1",
          "text": "The pricing fix is up: PR #2007 against develop, one commit." },
        { "role": "user", "id": "u2", "text": "Attach the spec and the tiers before review.",
          "turn": { "runId": "r2", "state": "settled" } },
        { "role": "assistant", "id": "a2",
          "text": "Send them over and I'll check the tiers against the spec." }
    ])
}

fn loaded(cx: &mut gpui::TestAppContext) -> Opened<'_> {
    let opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(snapshot(conversation()), cx)
    });
    draw(opened.cx);
    opened
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

fn pass(cx: &mut VisualTestContext, millis: u64) {
    cx.executor().advance_clock(Duration::from_millis(millis));
    draw(cx);
}

fn stage(opened: &mut Opened) -> Stage {
    opened
        .view
        .read_with(opened.cx, |view, cx| view.drop_light.read(cx).stage())
}

fn aim(opened: &mut Opened) -> Aim {
    opened
        .view
        .read_with(opened.cx, |view, cx| view.drop_light.read(cx).aim())
}

fn spots(opened: &mut Opened) -> (Point<gpui::Pixels>, Point<gpui::Pixels>) {
    let feed = opened
        .cx
        .debug_bounds("session-feed")
        .expect("the session feed");
    let dock = opened
        .cx
        .debug_bounds("session-dock")
        .expect("the composer dock");
    (point(feed.center().x, feed.top() + px(2.)), dock.center())
}

fn file(dir: &tempfile::TempDir, name: &str, bytes: u64) -> PathBuf {
    let path = dir.path().join(name);
    std::fs::File::create(&path)
        .expect("a synthetic file")
        .set_len(bytes)
        .expect("its size");
    path
}

fn enter(cx: &mut VisualTestContext, at: Point<gpui::Pixels>, paths: Vec<PathBuf>) {
    cx.simulate_event(FileDropEvent::Entered {
        position: at,
        paths: ExternalPaths(paths.into()),
    });
    draw(cx);
}

fn composer_of(opened: &mut Opened) -> Entity<Composer> {
    opened
        .view
        .read_with(opened.cx, |view, _| view.composer().clone())
}

fn asking_over_the_conversation() -> Result<Step<SessionTopic>, CommandError> {
    Ok(Step::Snapshot {
        data: serde_json::from_value(json!({ "kind": "snapshot", "value": {
            "projectId": "p", "app": "minicode", "revision": 1, "status": "idle",
            "createdAt": 0, "updatedAt": 0,
            "session": {
                "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
                "runtimeMode": "supervised", "title": "S", "cwd": "/work/atlas",
                "blocks": conversation(),
                "pendingQuestion": {
                    "requestId": "q-1", "title": "Next",
                    "questions": [{ "id": "next",
                        "prompt": "Which approach should the pricing fix take?",
                        "multiSelect": false, "allowCustom": true,
                        "options": [{ "id": "small", "label": "Small patch" },
                            { "id": "full", "label": "Full rewrite" }] }]
                }
            }
        }}))
        .expect("a session snapshot with a pending question"),
        cursor: "c1".into(),
    })
}

fn asked(cx: &mut gpui::TestAppContext) -> (Opened<'_>, Entity<QuestionForm>) {
    let opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(asking_over_the_conversation(), cx)
    });
    draw(opened.cx);
    let form = opened
        .view
        .read_with(opened.cx, |view, _| view.question_forms().first().cloned())
        .expect("the pending question is asked");
    (opened, form)
}

fn above_the_dock_bottom(opened: &mut Opened) -> Point<gpui::Pixels> {
    let dock = opened
        .cx
        .debug_bounds("session-dock")
        .expect("the composer dock");
    point(dock.center().x, dock.bottom() - px(12.))
}

fn answer_files(opened: &mut Opened, form: &Entity<QuestionForm>) -> usize {
    form.read_with(opened.cx, |form, _| {
        form.pages().files.values().flatten().count()
    })
}

#[gpui::test]
fn files_dragged_from_the_feed_to_the_dock_remain_armed_and_land_as_cards(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = loaded(cx);
    let composer = composer_of(&mut opened);
    let field = composer.read_with(opened.cx, |composer, _| composer.field().clone());
    field.update(opened.cx, |field, cx| {
        field.set_text("Keep this draft".to_owned(), cx);
        field.select(minicode_ui::field::Selection::caret(4), cx);
    });
    let caret = field.read_with(opened.cx, |field, _| field.selection().clone());
    let (upper, lower) = spots(&mut opened);
    assert!(opened.cx.debug_bounds("drop-light").is_none());
    let dir = tempfile::tempdir().expect("a temporary folder");
    enter(opened.cx, upper, vec![file(&dir, "notes.txt", 9)]);
    assert_eq!(stage(&mut opened), Stage::Active);
    assert!(opened.cx.debug_bounds("drop-light").is_some());
    assert!(opened.cx.debug_bounds("drop-light-pill").is_some());
    opened
        .cx
        .simulate_event(FileDropEvent::Pending { position: lower });
    draw(opened.cx);
    assert_eq!(stage(&mut opened), Stage::Active);
    opened
        .cx
        .simulate_event(FileDropEvent::Submit { position: lower });
    assert_eq!(stage(&mut opened), Stage::Leaving { dropped: true });
    pass(opened.cx, 500);
    assert_eq!(stage(&mut opened), Stage::Idle);
    assert!(opened.cx.debug_bounds("drop-light").is_none());
    assert_eq!(
        composer.read_with(opened.cx, |composer, _| composer.files().len()),
        1
    );
    assert!(opened.cx.debug_bounds("composer-file-notes.txt").is_some());
    field.read_with(opened.cx, |field, _| {
        assert_eq!(field.text(), "Keep this draft");
        assert_eq!(field.selection(), &caret);
    });
}

#[gpui::test]
fn leaving_the_window_or_pressing_escape_clears_the_overlay_with_nothing_attached(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = loaded(cx);
    let composer = composer_of(&mut opened);
    let (_, lower) = spots(&mut opened);
    let dir = tempfile::tempdir().expect("a temporary folder");
    let notes = file(&dir, "notes.txt", 9);
    enter(opened.cx, lower, vec![notes.clone()]);
    assert_eq!(stage(&mut opened), Stage::Active);
    opened.cx.simulate_event(FileDropEvent::Exited);
    draw(opened.cx);
    assert_eq!(stage(&mut opened), Stage::Leaving { dropped: false });
    pass(opened.cx, 500);
    assert_eq!(stage(&mut opened), Stage::Idle);
    opened.cx.update(|window, cx| {
        window.focus(&composer.read(cx).field().focus_handle(cx), cx);
    });
    enter(opened.cx, lower, vec![notes]);
    assert_eq!(stage(&mut opened), Stage::Active);
    opened.cx.simulate_keystrokes("escape");
    assert_eq!(stage(&mut opened), Stage::Leaving { dropped: false });
    assert!(!opened.cx.update(|_, cx| cx.has_active_drag()));
    pass(opened.cx, 500);
    assert_eq!(stage(&mut opened), Stage::Idle);
    assert!(composer.read_with(opened.cx, |composer, _| composer.files().is_empty()));
}

#[gpui::test]
fn native_file_drops_cover_and_land_across_sparse_and_scrollable_feeds(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    let composer = composer_of(&mut opened);
    let dir = tempfile::tempdir().expect("a temporary folder");
    let mut attached = 0;
    for exchanges in [1, 24] {
        let blocks: Vec<_> = (0..exchanges)
            .flat_map(|i| {
                [
                    json!({"role": "user", "id": format!("u-{i}"), "text": "Check the feed."}),
                    json!({"role": "assistant", "id": format!("a-{i}"), "text": "Feed checked."}),
                ]
            })
            .collect();
        opened
            .view
            .update(opened.cx, |view, cx| view.step(snapshot(json!(blocks)), cx));
        draw(opened.cx);
        let feed_state = opened.view.read_with(opened.cx, |view, _| {
            let session = &view.live().value().expect("loaded session").session;
            assert_eq!(session.blocks.len(), exchanges * 2);
            view.transcript.feed().state().clone()
        });
        if exchanges > 1 {
            opened.view.update_in(opened.cx, |view, window, cx| {
                view.jump_to_latest(window, cx)
            });
            pass(opened.cx, 500);
            let before = feed_state.logical_scroll_top();
            let viewport = feed_state.viewport_bounds();
            opened.cx.simulate_event(gpui::ScrollWheelEvent {
                position: viewport.center(),
                delta: gpui::ScrollDelta::Pixels(point(px(0.), viewport.size.height)),
                ..Default::default()
            });
            pass(opened.cx, 500);
            let after = feed_state.logical_scroll_top();
            assert_ne!(
                (before.item_ix, before.offset_in_item),
                (after.item_ix, after.offset_in_item)
            );
        }
        for (x, y) in [(-1., -1.), (1., -1.), (0., 0.), (-1., 1.), (1., 1.)] {
            let feed = opened
                .cx
                .debug_bounds("session-feed")
                .expect("visible feed");
            let inset = px(2.);
            let at = point(
                feed.center().x + (feed.size.width / 2. - inset) * x,
                feed.center().y + (feed.size.height / 2. - inset) * y,
            );
            let name = format!("notes-{attached}.txt");
            enter(opened.cx, at, vec![file(&dir, &name, 9)]);
            pass(opened.cx, 700);
            let overlay = opened.cx.debug_bounds("drop-light").expect("full overlay");
            let dock = opened
                .cx
                .debug_bounds("session-dock")
                .expect("visible composer");
            assert_eq!(overlay.origin, feed.origin, "{at:?}");
            assert_eq!(overlay.size.width, feed.size.width, "{at:?}");
            assert_eq!(overlay.bottom(), dock.bottom(), "{at:?}");
            opened
                .cx
                .simulate_event(FileDropEvent::Submit { position: at });
            pass(opened.cx, 500);
            attached += 1;
            composer.read_with(opened.cx, |composer, _| {
                assert_eq!(composer.files().len(), attached, "{at:?}");
                assert!(composer.files().iter().any(|entry| entry.name == name));
            });
            assert!(opened.cx.debug_bounds("drop-light").is_none());
        }
    }
}

#[gpui::test]
fn a_file_over_the_limit_names_the_limit_over_the_target_and_attaches_nothing(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = loaded(cx);
    let composer = composer_of(&mut opened);
    let (_, lower) = spots(&mut opened);
    let dir = tempfile::tempdir().expect("a temporary folder");
    let recording = file(&dir, "recording.mov", 21 * 1024 * 1024);
    enter(opened.cx, lower, vec![recording]);
    assert_eq!(stage(&mut opened), Stage::Active);
    assert!(opened.cx.debug_bounds("drop-light-refused").is_some());
    assert!(opened.cx.debug_bounds("drop-light-pill").is_none());
    opened
        .cx
        .simulate_event(FileDropEvent::Submit { position: lower });
    assert_eq!(stage(&mut opened), Stage::Leaving { dropped: false });
    pass(opened.cx, 500);
    composer.read_with(opened.cx, |composer, _| {
        assert!(composer.files().is_empty());
        let notice = composer.file_notice().expect("the refusal");
        assert!(
            notice.contains("blob_upload_bytes=20971520") && notice.contains("recording.mov"),
            "{notice}"
        );
    });
}

#[gpui::test]
fn an_empty_feed_accepts_files_once_its_composer_unlocks(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    let mut opened = opened(cx);
    let composer = composer_of(&mut opened);
    let dir = tempfile::tempdir().expect("synthetic files");
    opened.machines.update(opened.cx, |machines, cx| {
        machines.connect(
            minicode_connection::machines::MachineId("atlas".into()),
            std::sync::Arc::new(NeverConnects),
            cx,
        )
    });
    click(opened.cx, "session-notice-try-again");
    assert_eq!(reading(&mut opened), Reading::Loading);
    let dock = opened
        .cx
        .debug_bounds("session-dock")
        .expect("loading conversation dock");
    let at = point(dock.center().x, dock.top() - px(30.));
    enter(opened.cx, at, vec![file(&dir, "loading.txt", 9)]);
    assert_eq!(stage(&mut opened), Stage::Idle);
    opened
        .cx
        .simulate_event(FileDropEvent::Submit { position: at });
    assert!(composer.read_with(opened.cx, |composer, _| composer.files().is_empty()));

    opened
        .view
        .update(opened.cx, |view, cx| view.step(snapshot(json!([])), cx));
    draw(opened.cx);
    let feed = opened
        .cx
        .debug_bounds("empty-session")
        .expect("empty conversation");
    let at = point(feed.center().x, feed.top() + px(30.));
    enter(opened.cx, at, vec![file(&dir, "empty.txt", 9)]);
    assert_eq!(opened.cx.debug_bounds("drop-light"), Some(feed));
    opened
        .cx
        .simulate_event(FileDropEvent::Submit { position: at });
    pass(opened.cx, 340);
    composer.read_with(opened.cx, |composer, _| {
        assert_eq!(composer.files().len(), 1);
        assert_eq!(composer.files()[0].name, "empty.txt");
    });
}

struct Covered {
    view: Entity<SessionView>,
    dialog: bool,
}

impl Render for Covered {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .size_full()
            .child(self.view.clone())
            .when(self.dialog, |host| {
                host.child(div().id("covering-dialog").absolute().inset_0().occlude())
            })
    }
}

#[gpui::test]
fn a_file_dragged_over_a_dialog_covering_the_pane_raises_nothing(cx: &mut gpui::TestAppContext) {
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let machines = cx.new(|_| {
        minicode_connection::machines::Machines::new(
            runtime.handle().clone(),
            crate::app::client_options(),
        )
    });
    let (host, cx) = cx.add_window_view(move |_, cx| {
        let machine = Machine {
            machines,
            id: minicode_connection::machines::MachineId("atlas".into()),
        };
        let composer = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
        let key = DraftKey {
            environment_id: "atlas".into(),
            session_id: "s-1".into(),
        };
        let view = cx.new(|cx| {
            SessionView::new(
                key,
                "row-1".into(),
                composer,
                machine,
                Rc::new(Clock::system()),
                cx,
            )
        });
        view.update(cx, |view, cx| view.step(snapshot(conversation()), cx));
        Covered { view, dialog: true }
    });
    draw(cx);
    let view = host.read_with(cx, |host, _| host.view.clone());
    let lower = point(
        px(400.),
        cx.update(|window, _| window.viewport_size().height) - px(80.),
    );
    let dir = tempfile::tempdir().expect("a temporary folder");
    enter(cx, lower, vec![file(&dir, "notes.txt", 9)]);
    let tide = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, cx| view.drop_light.read(cx).stage())
    };
    assert_eq!(tide(cx), Stage::Idle);
    host.update(cx, |host, cx| {
        host.dialog = false;
        cx.notify();
    });
    cx.simulate_event(FileDropEvent::Pending { position: lower });
    draw(cx);
    assert_eq!(tide(cx), Stage::Active);
    host.update(cx, |host, cx| {
        host.dialog = true;
        cx.notify();
    });
    draw(cx);
    cx.simulate_event(FileDropEvent::Pending { position: lower });
    draw(cx);
    assert_eq!(tide(cx), Stage::Leaving { dropped: false });
}

#[gpui::test]
fn the_pending_question_and_composer_keep_their_position_during_a_drag(
    cx: &mut gpui::TestAppContext,
) {
    let (mut opened, _) = asked(cx);
    click(opened.cx, "question-option-__custom__");
    assert!(opened.cx.debug_bounds(QUESTION_OTHER_FIELD).is_some());
    let tops = |opened: &mut Opened| {
        let form = opened
            .cx
            .debug_bounds("question-form")
            .expect("the question");
        let composer = opened.cx.debug_bounds("composer").expect("the composer");
        (form.top(), composer.top())
    };
    let (form_before, composer_before) = tops(&mut opened);
    let (upper, _) = spots(&mut opened);
    let dir = tempfile::tempdir().expect("a temporary folder");
    enter(opened.cx, upper, vec![file(&dir, "notes.txt", 9)]);
    pass(opened.cx, 500);
    assert_eq!(stage(&mut opened), Stage::Active);
    let (form_after, composer_after) = tops(&mut opened);
    assert_eq!((form_after, composer_after), (form_before, composer_before));
    assert!(
        opened.cx.debug_bounds("composer-drop").is_none(),
        "the written answer lights no drop zone of its own over the drop card"
    );
}

#[gpui::test]
fn an_open_written_answer_splits_the_drop_between_itself_and_the_composer(
    cx: &mut gpui::TestAppContext,
) {
    let (mut opened, form) = asked(cx);
    let composer = composer_of(&mut opened);
    let lower = above_the_dock_bottom(&mut opened);
    let dir = tempfile::tempdir().expect("a temporary folder");
    enter(opened.cx, lower, vec![file(&dir, "spec.txt", 9)]);
    assert_eq!(stage(&mut opened), Stage::Active);
    opened
        .cx
        .simulate_event(FileDropEvent::Submit { position: lower });
    pass(opened.cx, 500);
    assert_eq!(
        composer.read_with(opened.cx, |composer, _| composer.files().len()),
        1,
        "with Other closed the composer takes the file"
    );
    assert_eq!(answer_files(&mut opened, &form), 0);
    assert!(opened.cx.debug_bounds("drop-light-top").is_none());

    click(opened.cx, "question-option-__custom__");
    let (upper, _) = spots(&mut opened);
    let lower = above_the_dock_bottom(&mut opened);
    enter(opened.cx, lower, vec![file(&dir, "answer.txt", 9)]);
    assert_eq!(aim(&mut opened), Aim::Bottom);
    opened
        .cx
        .simulate_event(FileDropEvent::Pending { position: upper });
    draw(opened.cx);
    assert_eq!(stage(&mut opened), Stage::Active);
    assert_eq!(aim(&mut opened), Aim::Top);
    let top = opened
        .cx
        .debug_bounds("drop-light-top")
        .expect("the answer's half");
    let bottom = opened
        .cx
        .debug_bounds("drop-light-bottom")
        .expect("the message's half");
    let field = opened
        .cx
        .debug_bounds(QUESTION_OTHER_FIELD)
        .expect("the written answer");
    let message = opened.cx.debug_bounds("composer").expect("the composer");
    assert!(top.contains(&field.center()) && top.bottom() >= field.bottom());
    assert!(bottom.contains(&message.center()) && bottom.top() <= message.top());
    assert_eq!(top.bottom(), bottom.top());
    let pill = opened
        .cx
        .debug_bounds("drop-light-pill")
        .expect("the aimed half's label");
    assert!(top.contains(&pill.center()));
    opened
        .cx
        .simulate_event(FileDropEvent::Submit { position: upper });
    pass(opened.cx, 500);
    assert_eq!(answer_files(&mut opened, &form), 1);
    assert_eq!(
        composer.read_with(opened.cx, |composer, _| composer.files().len()),
        1,
        "the top half leaves the message alone"
    );

    enter(opened.cx, upper, vec![file(&dir, "message.txt", 9)]);
    opened
        .cx
        .simulate_event(FileDropEvent::Submit { position: lower });
    pass(opened.cx, 500);
    assert_eq!(answer_files(&mut opened, &form), 1);
    assert_eq!(
        composer.read_with(opened.cx, |composer, _| composer.files().len()),
        2,
        "the half under the release takes the file, not the one last hovered"
    );

    enter(
        opened.cx,
        upper,
        vec![file(&dir, "huge.mov", 148 * 1024 * 1024)],
    );
    assert!(opened.cx.debug_bounds("drop-light-refused").is_some());
    assert!(opened.cx.debug_bounds("drop-light-top").is_none());
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen Edge Light frames; set DROP_LIGHT_CAPTURE_OUT"]
fn capture_drop_light_states() {
    use crate::session_view::scroll_perf_tests::bench;
    use gpui::{AppContext as _, PlatformInput};

    let out = PathBuf::from(std::env::var_os("DROP_LIGHT_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("capture folder");
    let runtime = minicode_connection::runtime().expect("isolated runtime");
    let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
    let data = tempfile::tempdir().expect("isolated preferences");
    capture.app().update(|cx| {
        crate::settings::runtime::init(data.path(), cx);
        let theme = minicode_theme::derive_theme(&minicode_theme::Appearance {
            accent: Some(minicode_theme::Rgb {
                r: 0xf5,
                g: 0x9e,
                b: 0x0b,
            }),
            ..minicode_theme::DEFAULT_APPEARANCE
        });
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let machines = capture.app().new(|_| {
        minicode_connection::machines::Machines::new(
            runtime.handle().clone(),
            crate::app::client_options(),
        )
    });
    let window = capture
        .app()
        .open_window(gpui::size(px(900.), px(640.)), move |_, cx| {
            let machine = Machine {
                machines,
                id: minicode_connection::machines::MachineId("synthetic".into()),
            };
            let composer = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
            cx.new(|cx| {
                SessionView::new(
                    DraftKey {
                        environment_id: "synthetic".into(),
                        session_id: "s-1".into(),
                    },
                    "s-1".into(),
                    composer,
                    machine,
                    Rc::new(Clock::system()),
                    cx,
                )
            })
        })
        .expect("off-screen SessionView");
    bench::settle(&mut capture, window.into());
    window
        .update(capture.app(), |view, _, cx| {
            view.step(snapshot(conversation()), cx);
            view.composer().clone().update(cx, |composer, cx| {
                composer.set_text("Check the tiers against the spec.", cx);
            });
        })
        .expect("seed the conversation");
    bench::settle(&mut capture, window.into());

    let draw = |capture: &mut minicode_launch::headless::Capture, millis, name| {
        capture.app().advance_clock(Duration::from_millis(millis));
        capture
            .app()
            .update_window(window.into(), |_, window, cx| {
                window.simulate_next_frame(cx);
            })
            .expect("next frame");
        capture.app().run_until_parked();
        let image = capture
            .app()
            .capture_screenshot(window.into())
            .expect("capture");
        image
            .save(out.join(format!("minicode-{name}.png")))
            .expect("save");
        image
    };
    let dispatch = |capture: &mut minicode_launch::headless::Capture, event| {
        capture
            .app()
            .update_window(window.into(), |_, window, cx| {
                window.dispatch_event(PlatformInput::FileDrop(event), cx);
            })
            .expect("dispatch file drag");
        capture.app().run_until_parked();
    };
    let dir = tempfile::tempdir().expect("synthetic files");
    let spec = file(&dir, "pricing-spec.md", 186_368);
    let tiers = file(&dir, "tiers.csv", 4_096);
    let notes = file(&dir, "migration-notes.md", 9_216);
    let recording = file(&dir, "checkout-recording.mov", 148 * 1024 * 1024);
    let position = point(px(450.), px(204.));
    let entered = |paths: Vec<PathBuf>| FileDropEvent::Entered {
        position,
        paths: ExternalPaths(paths.into()),
    };

    let idle = draw(&mut capture, 0, "idle");
    dispatch(
        &mut capture,
        entered(vec![spec.clone(), tiers.clone(), notes.clone()]),
    );
    let entry = draw(&mut capture, 55, "entry");
    let active = draw(&mut capture, 405, "active");
    dispatch(&mut capture, FileDropEvent::Exited);
    let exit = draw(&mut capture, 45, "exit");
    let cleared = draw(&mut capture, 115, "cleared");
    assert_ne!(idle, entry);
    assert_ne!(entry, active);
    assert_ne!(active, exit);
    assert_eq!(idle, cleared, "leaving restores the idle pixels");
    dispatch(&mut capture, entered(vec![recording]));
    draw(&mut capture, 460, "refused");
    dispatch(&mut capture, FileDropEvent::Exited);
    draw(&mut capture, 160, "refused-cleared");

    dispatch(&mut capture, entered(vec![spec, tiers, notes]));
    draw(&mut capture, 460, "before-drop");
    dispatch(&mut capture, FileDropEvent::Submit { position });
    draw(&mut capture, 125, "landing");
    draw(&mut capture, 240, "attached");
    window
        .update(capture.app(), |view, _, cx| {
            assert_eq!(view.composer().read(cx).files().len(), 3);
            view.step(asking_over_the_conversation(), cx);
        })
        .expect("read attached drafts, then ask");
    draw(&mut capture, 0, "asking");
    let form = window
        .update(capture.app(), |view, _, _| view.question_forms()[0].clone())
        .expect("the pending question");
    for event in [
        PlatformInput::MouseDown(gpui::MouseDownEvent {
            button: gpui::MouseButton::Left,
            position: point(px(80.), px(396.)),
            click_count: 1,
            ..Default::default()
        }),
        PlatformInput::MouseUp(gpui::MouseUpEvent {
            button: gpui::MouseButton::Left,
            position: point(px(80.), px(396.)),
            click_count: 1,
            ..Default::default()
        }),
    ] {
        capture
            .app()
            .update_window(window.into(), |_, window, cx| {
                window.dispatch_event(event, cx);
            })
            .expect("open the written answer");
    }
    draw(&mut capture, 0, "answering");
    let shot = file(&dir, "player-black.png", 9_216);
    dispatch(&mut capture, entered(vec![shot.clone()]));
    draw(&mut capture, 460, "split-answer");
    dispatch(
        &mut capture,
        FileDropEvent::Pending {
            position: point(px(450.), px(560.)),
        },
    );
    draw(&mut capture, 200, "split-message");
    dispatch(&mut capture, FileDropEvent::Submit { position });
    draw(&mut capture, 125, "split-landing");
    draw(&mut capture, 400, "split-attached");
    assert_eq!(
        form.read_with(capture.app(), |form, _| form
            .pages()
            .files
            .values()
            .flatten()
            .count()),
        1
    );
}
