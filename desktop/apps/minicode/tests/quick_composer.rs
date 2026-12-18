#[path = "../../../crates/connection/tests/support/mod.rs"]
mod support;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::channel::oneshot;
use gpui::{AppContext, Entity, Focusable, TestAppContext, VisualTestContext};
use minicode_connection::link::ConnectInfo;
use minicode_connection::loopback_port;
use minicode_connection::machines::Machines;
use minicode_connection::minicode_protocol::blobs::{BlobReadParams, BlobsRead};
use minicode_native::link_preview::decode_base64;
use minicode_native::machine::Machine;
use minicode_native::project_picker::plain_mark;
use minicode_native::quick_composer::attachments::{ADDING, CaptureScreen};
use minicode_native::quick_composer::screenshot::SCREENSHOT_NAME;
use minicode_native::quick_composer::{QuickComposer, QuickEvent, QuickHost, QuickProject};
use minicode_native::workspace::held_creates::HeldCreate;
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::draft_files::{Bytes, DraftFile};

#[path = "quick_composer/action_effects.rs"]
mod action_effects;
#[path = "quick_composer/deferred.rs"]
mod deferred;
#[path = "quick_composer/reservations.rs"]
mod reservations;

const ATLAS: &str = "/Users/demo/code/atlas-api";
#[derive(Default)]
struct Calls {
    remembered: Vec<String>,
    revealed: Vec<String>,
    dismissed: usize,
    models: Vec<(String, String)>,
    held: Vec<HeldCreate>,
    refused: Vec<String>,
    created_drafts: Vec<String>,
    offline: bool,
    reserved_worktrees: std::collections::HashSet<String>,
    reserve_after_create: bool,
}

struct Served {
    server: support::MockServer,
    proxy: support::proxy::Proxy,
    sent: Arc<support::flow::Sent>,
    machine: Machine,
    runtime: tokio::runtime::Runtime,
}

impl Served {
    fn frames(&self, method: &str) -> Vec<serde_json::Value> {
        self.sent
            .frames
            .lock()
            .expect("sent frames")
            .iter()
            .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
            .filter(|frame| frame["method"] == method)
            .collect()
    }

    fn creates(&self) -> Vec<serde_json::Value> {
        self.frames("sessions.create")
    }
}

fn until<T>(
    view: &Entity<QuickComposer>,
    cx: &mut VisualTestContext,
    label: &str,
    mut probe: impl FnMut(&QuickComposer) -> Option<T>,
) -> T {
    until_rendered(view, cx, label, |view, _| probe(view))
}

fn until_rendered<T>(
    view: &Entity<QuickComposer>,
    cx: &mut VisualTestContext,
    label: &str,
    mut probe: impl FnMut(&QuickComposer, &gpui::App) -> Option<T>,
) -> T {
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        if let Some(found) = view.read_with(cx, |view, cx| probe(view, cx)) {
            return found;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "{label} did not happen: error {:?}",
            view.read_with(cx, |view, _| view.error().map(str::to_owned))
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

type Mounted<'a> = (
    Entity<QuickComposer>,
    &'a mut VisualTestContext,
    Rc<RefCell<Calls>>,
    Served,
);

type Captured = Result<Option<DraftFile>, String>;
type Captures = Rc<RefCell<VecDeque<oneshot::Receiver<Captured>>>>;
fn fake_capture(queued: &Captures) -> CaptureScreen {
    let queued = queued.clone();
    Rc::new(move |cx| {
        let next = queued
            .borrow_mut()
            .pop_front()
            .expect("a test queues every capture it takes");
        cx.spawn(async move |_| next.await.expect("the test answers the capture"))
    })
}

const SCREENSHOT_BYTES: &[u8] = b"\x89PNG fake";

fn screenshot() -> DraftFile {
    let bytes = SCREENSHOT_BYTES.to_vec();
    let size = bytes.len() as u64;
    DraftFile::new(
        Bytes::Held(Arc::new(bytes)),
        SCREENSHOT_NAME,
        Some("image/png"),
        size,
    )
}

fn mount(cx: &mut TestAppContext) -> Option<Mounted<'_>> {
    mount_with(cx, &Captures::default())
}

fn mount_with<'a>(cx: &'a mut TestAppContext, captures: &Captures) -> Option<Mounted<'a>> {
    cx.executor().allow_parking();
    cx.update(|cx| {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
        minicode_ui::field::bind_keys(cx);
    });
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = support::serve("demo");
    let proxy = runtime.block_on(support::proxy::Proxy::start(
        loopback_port(&server.url).expect("the mock server's port"),
    ));
    let source = Arc::new(ConnectInfo {
        url: proxy.url(),
        ticket: server.ticket.clone(),
    });
    let (options, sent) = support::flow::observed(support::options());
    let machine = cx.update(|cx| {
        let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options));
        Machine::local(machines, source, cx)
    });
    let outbox = machine.clone();
    let calls = Rc::new(RefCell::new(Calls::default()));
    let (remember, reveal, models, held, online, refused) = (
        calls.clone(),
        calls.clone(),
        calls.clone(),
        calls.clone(),
        calls.clone(),
        calls.clone(),
    );
    let checking = calls.clone();
    let guarded_frames = sent.clone();
    let host = QuickHost {
        worktree_check: Rc::new(move |path, _| {
            let checking = checking.borrow();
            let created = guarded_frames
                .frames
                .lock()
                .expect("sent frames")
                .iter()
                .any(|frame| frame.contains("\"method\":\"sessions.create\""));
            if checking.reserved_worktrees.contains(path)
                && (!checking.reserve_after_create || created)
            {
                Err(minicode_app_client::rules::worktree_reservations::REMOVING_MESSAGE.into())
            } else {
                Ok(())
            }
        }),
        projects: Rc::new(|_| {
            vec![
                QuickProject {
                    env: None,
                    id: "project-atlas".to_owned(),
                    cwd: ATLAS.to_owned(),
                    label: "atlas-api".to_owned(),
                    mark: plain_mark(ATLAS),
                },
                QuickProject {
                    env: None,
                    id: "project-minicode".to_owned(),
                    cwd: "/Users/demo/code/minicode".to_owned(),
                    label: "minicode".to_owned(),
                    mark: plain_mark("/Users/demo/code/minicode"),
                },
            ]
        }),
        machine: Rc::new(move |_, _| (!online.borrow().offline).then(|| machine.clone())),
        reveal: Rc::new(move |id, _| reveal.borrow_mut().revealed.push(id)),
        remember: Rc::new(move |cwd, _| remember.borrow_mut().remembered.push(cwd.to_owned())),
        last_project: Rc::new(|_| None),
        capture: fake_capture(captures),
        remember_model: Rc::new(move |choice, _| {
            models
                .borrow_mut()
                .models
                .push((choice.harness.as_str().to_owned(), choice.model));
        }),
        undo_window: Rc::new(|_| Some(2500)),
        hold_created: Rc::new(move |create, _| held.borrow_mut().held.push(create)),
        refused: Rc::new(move |launch, _| {
            let mut calls = refused.borrow_mut();
            if let Some(created) = launch.created {
                calls.created_drafts.push(created.session_id);
            }
            calls.refused.push(launch.text);
        }),
        send_notice: Rc::new(|_, _| {}),
    };
    let (view, cx) = cx.add_window_view(|_, cx| QuickComposer::new(host, cx));
    let dismissed = calls.clone();
    cx.update(|window, cx| {
        cx.subscribe(&view, move |_, event: &QuickEvent, _| match event {
            QuickEvent::Dismiss => dismissed.borrow_mut().dismissed += 1,
        })
        .detach();
        let prompt = view.read(cx).prompt().focus_handle(cx);
        window.focus(&prompt, cx);
    });
    until(&view, cx, "the model loads", |view| {
        view.is_ready().then_some(())
    });
    let served = Served {
        server,
        proxy,
        sent,
        machine: outbox,
        runtime,
    };
    Some((view, cx, calls, served))
}

#[gpui::test]
fn the_draft_command_saves_a_draft_and_closes_without_opening_it(cx: &mut TestAppContext) {
    let Some((view, cx, calls, _server)) = mount(cx) else {
        return;
    };
    assert_eq!(
        view.read_with(cx, |view, _| view.cwd().map(str::to_owned))
            .as_deref(),
        Some(ATLAS)
    );
    cx.simulate_input("/dr");
    assert_eq!(
        view.read_with(cx, |view, _| view.picker()),
        Some(minicode_native::quick_composer::Picker::Commands),
        "a leading slash lists the commands"
    );
    cx.simulate_keystrokes("enter");
    assert_eq!(
        view.read_with(cx, |view, cx| view.prompt().read(cx).text().to_owned()),
        "/draft "
    );
    assert_eq!(view.read_with(cx, |view, _| view.picker()), None);
    cx.simulate_input("Ship it");
    cx.simulate_keystrokes("enter");
    until(&view, cx, "the draft is saved", |view| {
        (calls.borrow().dismissed > 0 && !view.is_busy()).then_some(())
    });
    assert_eq!(
        view.read_with(cx, |view, _| view.error().map(str::to_owned)),
        None
    );
    assert_eq!(
        calls.borrow().remembered,
        [ATLAS],
        "the project is remembered for the next open"
    );
    assert!(
        calls.borrow().revealed.is_empty(),
        "enter starts without opening the session"
    );
    assert_eq!(
        view.read_with(cx, |view, cx| view.prompt().read(cx).text().to_owned()),
        ""
    );
}

#[gpui::test]
fn command_enter_starts_the_session_and_opens_it(cx: &mut TestAppContext) {
    let Some((view, cx, calls, _server)) = mount(cx) else {
        return;
    };
    cx.simulate_input("Fix the flaky test");
    cx.simulate_keystrokes("cmd-enter");
    until(&view, cx, "the session opens", |_| {
        (!calls.borrow().revealed.is_empty()).then_some(())
    });
    assert_eq!(calls.borrow().dismissed, 1);
    assert!(!calls.borrow().revealed[0].is_empty());
}

#[gpui::test]
fn escape_closes_an_open_picker_before_it_closes_the_composer(cx: &mut TestAppContext) {
    let Some((view, cx, calls, _server)) = mount(cx) else {
        return;
    };
    let label = view.read_with(cx, |view, cx| view.model_label(cx));
    assert!(
        !label.contains(':') && label != "Loading model…",
        "the footer names the model from the project's catalog, not its id: {label}"
    );
    cx.simulate_keystrokes("cmd-p");
    assert_eq!(
        view.read_with(cx, |view, _| view.picker()),
        Some(minicode_native::quick_composer::Picker::Project)
    );
    cx.simulate_keystrokes("escape");
    assert_eq!(view.read_with(cx, |view, _| view.picker()), None);
    assert_eq!(
        calls.borrow().dismissed,
        0,
        "the first escape only closes the picker"
    );
    cx.simulate_keystrokes("escape");
    assert_eq!(calls.borrow().dismissed, 1);
}

#[gpui::test]
fn choosing_a_new_worktree_in_the_git_menu_starts_the_session_in_a_fresh_worktree(
    cx: &mut TestAppContext,
) {
    use minicode_connection::minicode_protocol::sessions::WorkspaceMode;
    use minicode_native::quick_composer::workspace::GitKind;

    let Some((view, cx, calls, _keep)) = mount(cx) else {
        return;
    };
    until(&view, cx, "the branches load", |view| {
        view.git_enabled().then_some(())
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let at = cx
        .debug_bounds("quick-workspace")
        .expect("the workspace button")
        .center();
    cx.simulate_click(at, gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |view, _| view.git_open()),
        Some(GitKind::Workspace)
    );
    let popup = view
        .read_with(cx, |view, _| view.git_window())
        .expect("the git menu opens in its own window");
    let picker = popup
        .update(cx, |popup, _, _| popup.workspace_picker())
        .expect("the popup is open")
        .expect("the workspace menu holds the workspace picker");
    assert_eq!(
        picker.read_with(cx, |picker, _| picker.surface()),
        Some(minicode_native::source_control::workspace_picker::Surface::Mode),
        "the menu opens on the workspace choice"
    );
    let mut popup_cx = VisualTestContext::from_window(popup.into(), &cx.cx);
    popup_cx.update(|window, _| window.activate_window());
    popup_cx.run_until_parked();
    action_effects::fit_popup_before_input(&mut popup_cx);
    let row = popup_cx
        .debug_bounds("workspace-New worktree")
        .expect("the new worktree row is in the popup");
    popup_cx.simulate_click(row.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |view, _| view.git_open()),
        None,
        "a choice closes the menu"
    );
    assert_eq!(
        view.read_with(cx, |view, _| view.workspace().mode),
        WorkspaceMode::Worktree
    );
    view.update(cx, |view, cx| {
        view.prompt()
            .update(cx, |field, cx| field.set_text("Try it on a branch", cx));
        view.submit(false, cx);
    });
    until(&view, cx, "the session starts", |view| {
        (calls.borrow().dismissed > 0 && !view.is_busy()).then_some(())
    });
    assert_eq!(
        view.read_with(cx, |view, _| view.error().map(str::to_owned)),
        None
    );
}

fn take_screenshot(view: &Entity<QuickComposer>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| view.update(cx, |view, cx| view.take_screenshot(window, cx)));
    cx.run_until_parked();
}

fn queue(captures: &Captures) -> oneshot::Sender<Captured> {
    let (answer, waiting) = oneshot::channel();
    captures.borrow_mut().push_back(waiting);
    answer
}

#[gpui::test]
fn a_screenshot_alone_starts_a_session_once_the_capture_lands(cx: &mut TestAppContext) {
    let captures = Captures::default();
    let Some((view, cx, calls, served)) = mount_with(cx, &captures) else {
        return;
    };
    let answer = queue(&captures);
    take_screenshot(&view, cx);
    assert!(view.read_with(cx, |view, _| view.is_adding()));
    assert!(
        cx.debug_bounds("quick-adding").is_some(),
        "the footer says {ADDING} while the capture runs"
    );
    assert!(
        !view.read_with(cx, |view, cx| view.can_submit(cx)),
        "nothing starts while a capture is still running"
    );
    answer
        .send(Ok(Some(screenshot())))
        .expect("the capture waits");
    cx.run_until_parked();
    let names: Vec<String> = view.read_with(cx, |view, _| {
        view.files().iter().map(|file| file.name.clone()).collect()
    });
    assert_eq!(names, [SCREENSHOT_NAME]);
    assert!(!view.read_with(cx, |view, _| view.is_adding()));
    assert!(
        cx.debug_bounds("composer-file-Screenshot.png").is_some(),
        "the capture shows as a chip"
    );
    assert!(
        view.read_with(cx, |view, cx| view.can_submit(cx)),
        "an attachment with an empty prompt can start a session"
    );
    view.update(cx, |view, cx| view.submit(false, cx));
    until(&view, cx, "the session starts", |view| {
        (calls.borrow().dismissed > 0 && !view.is_busy()).then_some(())
    });
    assert_eq!(
        view.read_with(cx, |view, _| view.error().map(str::to_owned)),
        None
    );
    assert!(
        view.read_with(cx, |view, _| view.files().is_empty()),
        "a started session takes its attachments with it"
    );
    let creates = served.creates();
    let blob = creates
        .last()
        .and_then(|create| create["params"]["initialMessage"]["attachments"][0]["blobId"].as_str())
        .unwrap_or_else(|| panic!("the session starts with the uploaded screenshot: {creates:?}"))
        .to_owned();
    let control = support::mock_fault::FaultControl::open(served.runtime.handle(), &served.server);
    let stored = control.call::<BlobsRead>(BlobReadParams {
        id: blob,
        offset: 0,
        length: None,
        app: None,
    });
    assert_eq!(
        (stored.name.as_str(), stored.mime_type.as_str()),
        (SCREENSHOT_NAME, "image/png")
    );
    assert_eq!(
        decode_base64(&stored.data).expect("the mock answers base64"),
        SCREENSHOT_BYTES,
        "the daemon holds the captured bytes"
    );
}

#[gpui::test]
fn a_failed_screenshot_names_its_reason_and_a_cancelled_one_says_nothing(cx: &mut TestAppContext) {
    let captures = Captures::default();
    let Some((view, cx, _calls, _server)) = mount_with(cx, &captures) else {
        return;
    };
    queue(&captures)
        .send(Err("Could not take a screenshot: no display".to_owned()))
        .expect("the capture waits");
    take_screenshot(&view, cx);
    assert_eq!(
        view.read_with(cx, |view, _| view.error().map(str::to_owned))
            .as_deref(),
        Some("Could not take a screenshot: no display")
    );
    queue(&captures).send(Ok(None)).expect("the capture waits");
    take_screenshot(&view, cx);
    assert_eq!(
        view.read_with(cx, |view, _| view.error().map(str::to_owned)),
        None,
        "a cancelled selection clears the old error and adds nothing"
    );
    assert!(view.read_with(cx, |view, _| view.files().is_empty()));
    assert!(!view.read_with(cx, |view, _| view.is_adding()));
}

fn click(cx: &mut VisualTestContext, selector: String) {
    cx.executor().advance_clock(Duration::from_millis(240));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let selector: &'static str = Box::leak(selector.into_boxed_str());
    let at = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is on screen"))
        .center();
    cx.simulate_click(at, gpui::Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn opening_a_picker_fits_each_intermediate_frame_and_reduced_motion_skips_the_tween(
    cx: &mut TestAppContext,
) {
    let Some((view, cx, _calls, _server)) = mount(cx) else {
        return;
    };
    let bounds = |cx: &mut VisualTestContext, selector: &'static str| {
        cx.debug_bounds(selector).expect(selector).size.height
    };
    let base = bounds(cx, "quick-composer-frame");
    cx.simulate_keystrokes("cmd-p");
    assert_eq!(bounds(cx, "quick-composer-frame"), base);
    let target = bounds(cx, "quick-composer");
    assert!(target > base);
    cx.executor().advance_clock(Duration::from_millis(120));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let middle = bounds(cx, "quick-composer-frame");
    assert!(
        middle > base && middle < target,
        "{base:?} < {middle:?} < {target:?}"
    );
    assert!((cx.update(|window, _| window.bounds().size.height) - middle).abs() <= gpui::px(0.5));
    cx.executor().advance_clock(Duration::from_millis(120));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert_eq!(bounds(cx, "quick-composer-frame"), target);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    cx.simulate_keystrokes("escape");
    assert_eq!(view.read_with(cx, |view, _| view.picker()), None);
    assert_eq!(
        bounds(cx, "quick-composer-frame"),
        bounds(cx, "quick-composer")
    );
    cx.simulate_keystrokes("cmd-.");
    let frame = cx.debug_bounds("quick-composer-frame").expect("card");
    let track = cx
        .debug_bounds("model-reasoning-track")
        .expect("the model slider is visible, not clipped below the card");
    assert!(
        track.bottom() <= frame.bottom(),
        "{track:?} inside {frame:?}"
    );
}

#[gpui::test]
fn command_period_opens_the_model_selector_and_a_clicked_row_becomes_the_launch_model(
    cx: &mut TestAppContext,
) {
    use minicode_native::quick_composer::Picker;

    let Some((view, cx, calls, served)) = mount(cx) else {
        return;
    };
    cx.simulate_keystrokes("cmd-.");
    assert_eq!(
        view.read_with(cx, |view, _| view.picker()),
        Some(Picker::Model),
        "⌘. opens the model selector"
    );
    let picker = view
        .read_with(cx, |view, _| view.model_picker().cloned())
        .expect("a loaded project has a model picker");
    let started = Instant::now();
    let (current, other) = loop {
        cx.run_until_parked();
        let found = picker.read_with(cx, |picker, cx| {
            let current = picker.current(cx);
            let state = picker.state(cx)?;
            let other = minicode_app_client::rules::catalog::HARNESSES
                .iter()
                .filter(|harness| **harness != current.harness)
                .find_map(|harness| state.models(harness).first())
                .cloned()?;
            Some((current, other))
        });
        if let Some(found) = found {
            break found;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "another harness's models did not load"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(
        cx.debug_bounds("model-selector").is_some() && cx.debug_bounds("model-tabs").is_some(),
        "the selector draws inline with its provider tabs"
    );
    click(cx, format!("model-tab-{}", other.harness.as_str()));
    click(cx, format!("model-row-{}", other.id));
    assert_eq!(
        picker.read_with(cx, |picker, cx| picker.current(cx).id),
        other.id,
        "the clicked row is the model the session starts with"
    );
    assert_ne!(other.id, current.id);
    assert_eq!(
        view.read_with(cx, |view, _| view.picker()),
        Some(Picker::Model),
        "picking keeps the selector open, as the inline browser does"
    );
    cx.simulate_keystrokes("escape");
    assert_eq!(view.read_with(cx, |view, _| view.picker()), None);
    assert_eq!(
        calls.borrow().dismissed,
        0,
        "escape closes the selector, not the composer"
    );
    view.update_in(cx, |view, window, cx| {
        view.open_picker(Picker::Permissions, window, cx);
        view.choose(3, cx);
        view.focus_prompt(window, cx);
    });
    cx.simulate_keystrokes("cmd-p down enter");
    let picker = until(&view, cx, "the other project's catalog loads", |view| {
        view.model_picker().cloned()
    });
    assert_eq!(
        picker.read_with(cx, |picker, cx| picker.current(cx).id),
        other.id,
        "a project on the same machine keeps the chosen model"
    );
    assert_eq!(
        view.read_with(cx, |view, _| view.runtime_mode()),
        minicode_connection::minicode_protocol::sessions::RuntimeMode::FullAccess
    );
    view.update(cx, |view, cx| {
        view.prompt()
            .update(cx, |field, cx| field.set_text("Try the other model", cx));
        view.submit(false, cx);
    });
    until(&view, cx, "the session starts", |view| {
        (calls.borrow().dismissed > 0 && !view.is_busy()).then_some(())
    });
    assert_eq!(
        calls.borrow().models,
        [(other.harness.as_str().to_owned(), other.id.clone())],
        "a started session records its model as the most recent pick"
    );
    until(&view, cx, "the last-used model is written", |_| {
        served
            .frames("settings.set")
            .iter()
            .any(|frame| {
                frame["params"]["key"] == "models.lastUsed"
                    && frame["params"]["value"]["model"] == other.id.as_str()
            })
            .then_some(())
    });
    cx.simulate_keystrokes("cmd-.");
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        let saved = picker.read_with(cx, |picker, _| {
            picker
                .last_used()
                .map(|last| (last.harness, last.model.clone()))
        });
        if saved == Some((Some(other.harness), Some(other.id.clone()))) {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the machine's last-used model is still {saved:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui::test]
fn arrows_in_the_command_list_move_the_highlight_and_leave_the_caret(cx: &mut TestAppContext) {
    let Some((view, cx, _calls, _server)) = mount(cx) else {
        return;
    };
    cx.simulate_input("/d");
    cx.simulate_keystrokes("up down up");
    cx.simulate_input("r");
    assert_eq!(
        view.read_with(cx, |view, cx| view.prompt().read(cx).text().to_owned()),
        "/dr",
        "an arrow the list takes does not also move the prompt's caret"
    );
    view.update(cx, |view, cx| {
        view.prompt().update(cx, |field, cx| {
            field.set_text("  /dr Keep the arguments", cx);
            field.select_range(5..5, cx);
        })
    });
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |view, _| view.picker()),
        Some(minicode_native::quick_composer::Picker::Commands)
    );
    cx.simulate_keystrokes("tab");
    assert_eq!(prompt_text(&view, cx), "  /draft Keep the arguments");
}

fn prompt_text(view: &Entity<QuickComposer>, cx: &mut VisualTestContext) -> String {
    view.read_with(cx, |view, cx| view.prompt().read(cx).text().to_owned())
}

#[gpui::test]
fn a_launch_creates_once_with_the_undo_window_and_holds_its_command_for_the_revealed_pane(
    cx: &mut TestAppContext,
) {
    let Some((view, cx, calls, served)) = mount(cx) else {
        return;
    };
    cx.simulate_input("Held quick launch");
    cx.simulate_keystrokes("cmd-enter");
    until(&view, cx, "the session opens", |_| {
        (!calls.borrow().revealed.is_empty()).then_some(())
    });
    let creates = served.creates();
    assert_eq!(creates.len(), 1, "one launch is one sessions.create");
    assert_eq!(
        creates[0]["params"]["initialMessage"]["undoMs"], 2500,
        "the first message waits out the machine's Undo window"
    );
    let calls = calls.borrow();
    assert_eq!(
        calls.held.len(),
        1,
        "the launch's hold is handed to the workspace"
    );
    let held = &calls.held[0];
    assert_eq!(
        creates[0]["commandId"].as_str(),
        Some(held.command_id.as_str()),
        "the pane can take back the message the create holds under its command ID"
    );
    assert_eq!(calls.revealed, std::slice::from_ref(&held.row_id));
    assert_eq!(held.project_id, "project-atlas");
    assert_eq!(
        held.auto_worktree, None,
        "a launch in the checkout made no worktree"
    );
}

#[gpui::test]
fn a_reopened_panel_retries_an_unreachable_machine_and_two_hidden_launches_each_create_once(
    cx: &mut TestAppContext,
) {
    let Some((view, cx, calls, served)) = mount(cx) else {
        return;
    };
    calls.borrow_mut().offline = true;
    view.update(cx, |view, cx| view.shown(cx));
    cx.run_until_parked();
    assert!(
        !view.read_with(cx, |view, _| view.is_ready()),
        "without its machine the panel has no model to launch with"
    );
    calls.borrow_mut().offline = false;
    for (launched, text) in ["First hidden launch", "Second hidden launch"]
        .into_iter()
        .enumerate()
    {
        action_effects::reopen_after_launch(&view, cx);
        cx.simulate_input(text);
        cx.simulate_keystrokes("enter");
        assert_eq!(
            calls.borrow().dismissed,
            launched + 1,
            "the panel closes as the launch is handed over"
        );
    }
    until(&view, cx, "both launches settle", |view| {
        (!view.is_busy()).then_some(())
    });
    let creates = served.creates();
    let texts: Vec<_> = creates
        .iter()
        .map(|create| create["params"]["initialMessage"]["text"].clone())
        .collect();
    assert_eq!(texts, ["First hidden launch", "Second hidden launch"]);
    assert_ne!(creates[0]["commandId"], creates[1]["commandId"]);
    let calls = calls.borrow();
    let held: Vec<_> = calls
        .held
        .iter()
        .map(|held| held.command_id.as_str())
        .collect();
    let sent: Vec<_> = creates
        .iter()
        .filter_map(|create| create["commandId"].as_str())
        .collect();
    assert_eq!(held, sent, "each launch is held once, in order");
    assert!(calls.revealed.is_empty(), "hidden launches open nothing");
}

#[gpui::test]
fn an_uncertain_launch_is_left_to_the_outbox_and_closes_the_panel(cx: &mut TestAppContext) {
    let Some((view, cx, calls, served)) = mount(cx) else {
        return;
    };
    served.proxy.hold_answers(true);
    cx.simulate_input("Uncertain quick launch");
    cx.simulate_keystrokes("enter");
    until(&view, cx, "the create leaves the panel", |_| {
        (!served.creates().is_empty()).then_some(())
    });
    served.runtime.block_on(served.proxy.sever());
    served.proxy.hold_answers(false);
    until(&view, cx, "the launch settles", |view| {
        (!view.is_busy()).then_some(())
    });
    assert_eq!(
        view.read_with(cx, |view, _| view.error().map(str::to_owned)),
        None
    );
    assert_eq!(
        calls.borrow().dismissed,
        1,
        "the outbox owns the launch now"
    );
    assert_eq!(
        prompt_text(&view, cx),
        "",
        "nothing invites a second create"
    );
    let uncertain = cx.read(|cx| {
        served
            .machine
            .machines
            .read(cx)
            .uncertain(&served.machine.id)
    });
    assert_eq!(uncertain.len(), 1, "the machine's outbox keeps the create");
    let commands: std::collections::HashSet<_> = served
        .creates()
        .iter()
        .map(|create| create["commandId"].clone())
        .collect();
    assert_eq!(commands.len(), 1, "any resend is the same command");
    assert!(calls.borrow().held.is_empty() && calls.borrow().revealed.is_empty());
    assert!(
        calls.borrow().refused.is_empty(),
        "an unknown outcome is not a refusal"
    );
}

#[gpui::test]
fn a_refused_launch_hands_its_prompt_back_once_and_the_next_launch_goes(cx: &mut TestAppContext) {
    let Some((view, cx, calls, served)) = mount(cx) else {
        return;
    };
    support::mock_fault::FaultControl::open(served.runtime.handle(), &served.server).send(
        serde_json::json!({
            "action": "fail",
            "method": "sessions.create",
            "times": 1,
            "error": support::mock_fault::wire_error("unavailable", "The harness is not installed."),
        }),
    );
    cx.simulate_input("Refused by the daemon for good");
    cx.simulate_keystrokes("cmd-enter");
    assert_eq!(calls.borrow().dismissed, 1, "the panel closes on submit");
    until(&view, cx, "the refusal arrives", |view| {
        (!view.is_busy()).then_some(())
    });
    assert!(
        view.read_with(cx, |view, _| view
            .error()
            .is_some_and(|error| error.contains("not installed"))),
        "the panel keeps the refusal until the next launch"
    );
    assert_eq!(
        calls.borrow().refused,
        ["Refused by the daemon for good"],
        "the refusal hands its prompt back once"
    );
    assert!(
        calls.borrow().revealed.is_empty(),
        "a refused launch opens nothing"
    );
    action_effects::reopen_after_launch(&view, cx);
    cx.simulate_input("The launch after it");
    cx.simulate_keystrokes("enter");
    until(&view, cx, "the next launch settles", |view| {
        (!view.is_busy()).then_some(())
    });
    assert_eq!(
        view.read_with(cx, |view, _| view.error().map(str::to_owned)),
        None
    );
    let texts: Vec<_> = served
        .creates()
        .iter()
        .map(|create| create["params"]["initialMessage"]["text"].clone())
        .collect();
    assert_eq!(
        texts,
        ["Refused by the daemon for good", "The launch after it"]
    );
    assert_eq!(calls.borrow().refused.len(), 1);
    assert_eq!(
        calls.borrow().held.len(),
        1,
        "only the next launch holds a message"
    );
}

fn renamed(
    state: &minicode_app_client::rules::models::ModelCatalogState,
    harness: minicode_connection::minicode_protocol::HarnessId,
    id: &str,
    name: &str,
) -> minicode_app_client::rules::models::ModelCatalogState {
    let models = state
        .models(&harness)
        .iter()
        .cloned()
        .map(|mut model| {
            if model.id == id {
                model.name = name.to_owned();
            }
            model
        })
        .collect();
    let catalog = minicode_connection::minicode_protocol::sessions::HostModelCatalog {
        models: [(harness, models)].into(),
        errors: Default::default(),
    };
    state
        .read(harness, &catalog)
        .unwrap_or_else(|| state.clone())
}

#[gpui::test]
fn the_launch_model_is_named_from_the_projects_catalog_not_the_machines(cx: &mut TestAppContext) {
    use minicode_connection::model_catalogs::ModelCatalogs;

    let Some((view, cx, _calls, served)) = mount(cx) else {
        return;
    };
    let picker = view
        .read_with(cx, |view, _| view.model_picker().cloned())
        .expect("a loaded project has a model picker");
    let current = picker.read_with(cx, |picker, cx| picker.current(cx));
    let loaded = picker
        .read_with(cx, |picker, cx| picker.state(cx).cloned())
        .expect("the project's catalog is loaded");
    let (machines, id) = (served.machine.machines.clone(), served.machine.id.clone());
    cx.update(|_, cx| {
        ModelCatalogs::shared(cx).update(cx, |catalogs, cx| {
            let named = |name| renamed(&loaded, current.harness, &current.id, name);
            catalogs.set_state(&machines, &id, None, named("Machine-wide name"), cx);
            catalogs.set_state(
                &machines,
                &id,
                Some("project-atlas"),
                named("Atlas name"),
                cx,
            );
        })
    });
    cx.run_until_parked();
    let footer_name = view.read_with(cx, |view, cx| view.model_label(cx));
    let picker_name = picker.read_with(cx, |picker, cx| picker.current(cx).name);
    assert_eq!(
        (footer_name.as_str(), picker_name.as_str()),
        ("Atlas name", "Atlas name"),
        "the footer and selector both use the project's catalog name"
    );
}
