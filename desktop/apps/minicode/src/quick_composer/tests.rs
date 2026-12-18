use minicode_connection::minicode_protocol::HarnessId;

use super::*;
use crate::project_picker::plain_mark;

fn project(cwd: &str) -> QuickProject {
    QuickProject {
        env: None,
        id: format!("id-{cwd}"),
        cwd: cwd.to_owned(),
        label: project_name(cwd).to_owned(),
        mark: plain_mark(cwd),
    }
}

#[test]
fn only_a_leading_whole_draft_command_makes_the_prompt_a_draft() {
    assert_eq!(
        quick_prompt_mode("/draft Ship it"),
        ("Ship it".to_owned(), true)
    );
    assert_eq!(quick_prompt_mode("/draft"), (String::new(), true));
    assert_eq!(
        quick_prompt_mode("/drafts Ship it"),
        ("/drafts Ship it".to_owned(), false),
        "a longer command name is not the draft command"
    );
    assert_eq!(
        quick_prompt_mode("Ship /draft"),
        ("Ship /draft".to_owned(), false)
    );
}

#[test]
fn the_command_list_follows_the_slash_token_and_says_when_nothing_matches() {
    let query = |text: &str, caret| leading_slash_token(text, caret).map(|token| token.query);
    assert_eq!(query("/dr", 3).as_deref(), Some("dr"));
    assert_eq!(
        query("/draft now", 10),
        None,
        "a typed argument closes the list"
    );
    assert_eq!(query("draft", 5), None);
    assert_eq!(query("  /dr later", 5).as_deref(), Some("dr"));
    assert_eq!(query("/draft now", 3).as_deref(), Some("dr"));
    assert_eq!(query("text /dr", 8), None);
    assert!(draft_command_matches(""));
    assert!(draft_command_matches("dra"));
    assert!(
        draft_command_matches("agent"),
        "the description matches too"
    );
    assert!(!draft_command_matches("zzz"));
}

#[test]
fn the_remembered_project_opens_first_while_it_is_still_listed() {
    let projects = vec![project("/w/atlas"), project("/w/zeron")];
    assert_eq!(
        initial_quick_project(&projects, Some("/w/zeron")).as_deref(),
        Some("/w/zeron")
    );
    assert_eq!(
        initial_quick_project(&projects, Some("/w/gone")).as_deref(),
        Some("/w/atlas"),
        "a project closed since falls back to the first"
    );
    assert_eq!(initial_quick_project(&[], Some("/w/atlas")), None);
    assert_eq!(
        initial_quick_project(&projects, Some("/w/zeron/")).as_deref(),
        Some("/w/zeron")
    );
}

#[test]
fn the_project_search_matches_name_and_parent_case_blind() {
    let projects = vec![project("/w/atlas"), project("/other/Zeron")];
    let found = |query: &str| -> Vec<String> {
        filter_quick_projects(&projects, query)
            .into_iter()
            .map(|project| project.cwd.clone())
            .collect()
    };
    assert_eq!(found("ZER"), ["/other/Zeron"]);
    assert_eq!(found("other"), ["/other/Zeron"]);
    assert_eq!(found(" ").len(), 2);
}

#[test]
fn submitting_names_what_is_missing() {
    assert_eq!(
        submit_problem("  ", false, Some("/w")),
        Some("Write a prompt first.")
    );
    assert_eq!(
        submit_problem("  ", true, Some("/w")),
        None,
        "attachments alone are enough to start"
    );
    assert_eq!(
        submit_problem("go", false, None),
        Some("Pick a project first.")
    );
    let long = "x".repeat(256 * 1024 + 1);
    assert_eq!(
        submit_problem(&long, false, Some("/w")),
        None,
        "a supported prompt is not rejected by a Quick Composer-only cap"
    );
    assert_eq!(submit_problem("go", false, Some("/w")), None);
}

#[test]
fn the_placeholder_names_the_harness_and_project_or_asks_for_a_project() {
    let claude = HarnessId::new("claude");
    assert_eq!(
        quick_placeholder(Some(&claude), Some("/w/atlas-api")),
        "Start a Claude Code session in atlas-api…"
    );
    assert_eq!(
        quick_placeholder(Some(&claude), None),
        "Open a project in Minicode first"
    );
}

#[gpui::test]
fn recording_the_shortcut_stores_its_accelerator_and_a_refused_one_stores_nothing(
    cx: &mut gpui::TestAppContext,
) {
    use std::cell::RefCell;

    use minicode_app_client::rules::quick_shortcut::QUICK_COMPOSER_SHORTCUT_KEY;

    use crate::device::DeviceSettings;
    use crate::shortcuts::Shortcuts;

    let data = tempfile::tempdir().expect("a temporary data root");
    let store = Rc::new(RefCell::new(DeviceSettings::load(data.path())));
    let shortcuts =
        Shortcuts::from_defaults(vec![("App: New Window".into(), "cmd-shift-n".into())]);
    let stored = || {
        store
            .borrow()
            .get(QUICK_COMPOSER_SHORTCUT_KEY)
            .map(str::to_owned)
    };
    cx.update(|cx| panel::record_shortcut(&shortcuts, "cmd-shift-k", &store, cx))
        .expect("a free global chord is kept");
    assert_eq!(stored().as_deref(), Some("Command+Shift+KeyK"));
    assert_eq!(
        cx.update(|cx| panel::record_shortcut(&shortcuts, "cmd-shift-n", &store, cx)),
        Err("Shortcut belongs to App: New Window".to_owned())
    );
    assert_eq!(
        cx.update(|cx| panel::record_shortcut(&shortcuts, "alt-k", &store, cx)),
        Err("Quick Composer needs ⌘ or Ctrl as a global hotkey".to_owned()),
        "an Option-only chord cannot be a global hotkey"
    );
    assert_eq!(
        stored().as_deref(),
        Some("Command+Shift+KeyK"),
        "a refusal keeps the last shortcut"
    );
}

fn quiet_host(capture: super::attachments::CaptureScreen) -> QuickHost {
    QuickHost {
        worktree_check: Rc::new(|_, _| Ok(())),
        projects: Rc::new(|_| Vec::new()),
        machine: Rc::new(|_, _| None),
        reveal: Rc::new(|_, _| {}),
        remember: Rc::new(|_, _| {}),
        last_project: Rc::new(|_| None),
        capture,
        remember_model: Rc::new(|_, _| {}),
        undo_window: Rc::new(|_| None),
        hold_created: Rc::new(|_, _| {}),
        refused: Rc::new(|_, _| {}),
        send_notice: Rc::new(|_, _| {}),
    }
}

#[gpui::test]
fn a_screenshot_pasted_while_another_is_being_taken_is_kept_and_added_after_it(
    cx: &mut gpui::TestAppContext,
) {
    type Captured = Result<Option<DraftFile>, String>;
    let (finish, finished) = futures::channel::oneshot::channel::<Captured>();
    let finished = Rc::new(std::cell::RefCell::new(Some(finished)));
    let capture: super::attachments::CaptureScreen = Rc::new(move |cx| {
        let finished = finished.borrow_mut().take();
        cx.spawn(async move |_| match finished {
            Some(finished) => finished.await.unwrap_or(Ok(None)),
            None => Ok(None),
        })
    });
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (quick, cx) = cx.add_window_view(|_, cx| QuickComposer::new(quiet_host(capture), cx));
    quick.update_in(cx, |quick, window, cx| quick.take_screenshot(window, cx));
    assert!(quick.read_with(cx, |quick, _| quick.is_adding()));
    let image = gpui::Image::from_bytes(gpui::ImageFormat::Png, b"synthetic png".to_vec());
    cx.write_to_clipboard(gpui::ClipboardItem::new_image(&image));
    let consumed = quick.update(cx, |quick, cx| quick.paste(cx));
    assert!(
        consumed,
        "the paste is the composer's, not the prompt's text"
    );
    assert!(quick.read_with(cx, |quick, _| quick.files().is_empty()));
    let _ = finish.send(Ok(None));
    cx.run_until_parked();
    assert_eq!(
        quick.read_with(cx, |quick, _| quick.files().len()),
        1,
        "the pasted screenshot joins once the other collection ends"
    );
}

fn open_quick_view(
    projects: Vec<QuickProject>,
    cx: &mut gpui::TestAppContext,
) -> (gpui::Entity<QuickComposer>, &mut gpui::VisualTestContext) {
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let listed = Rc::new(projects);
    let mut host = quiet_host(Rc::new(|_| gpui::Task::ready(Ok(None))));
    host.projects = Rc::new(move |_| listed.as_ref().clone());
    let (quick, cx) = cx.add_window_view(|_, cx| QuickComposer::new(host, cx));
    quick.update_in(cx, |quick, window, cx| {
        quick.shown(cx);
        quick.focus_prompt(window, cx);
    });
    cx.run_until_parked();
    (quick, cx)
}

#[gpui::test]
fn quick_composer_placeholder_bounds_stay_fixed_when_its_controls_are_pressed(
    cx: &mut gpui::TestAppContext,
) {
    let (quick, cx) = open_quick_view(vec![project("/synthetic/p")], cx);
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let bounds = |cx: &mut gpui::VisualTestContext| {
        quick.read_with(cx, |quick, cx| {
            quick
                .prompt
                .read(cx)
                .text_bounds()
                .expect("prompt laid out")
        })
    };
    let before = bounds(cx);
    for selector in ["quick-project", "quick-model", "quick-permissions"] {
        let target = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is drawn"));
        cx.simulate_mouse_down(
            target.center(),
            gpui::MouseButton::Left,
            gpui::Modifiers::none(),
        );
        cx.run_until_parked();
        assert_eq!(bounds(cx), before, "{selector} press");
        cx.simulate_mouse_up(
            target.center(),
            gpui::MouseButton::Left,
            gpui::Modifiers::none(),
        );
        cx.run_until_parked();
        assert_eq!(bounds(cx), before, "{selector} release");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(bounds(cx), before, "{selector} closed");
    }
    quick.update_in(cx, |quick, window, cx| quick.focus_prompt(window, cx));
    cx.run_until_parked();
    assert_eq!(bounds(cx), before, "focused prompt");
    cx.update(|window, cx| window.blur(cx));
    cx.run_until_parked();
    assert_eq!(bounds(cx), before, "blurred prompt");
}

#[gpui::test]
fn arrowing_down_a_long_project_list_keeps_the_highlighted_project_in_view(
    cx: &mut gpui::TestAppContext,
) {
    let projects = (0..30)
        .map(|index| project(&format!("/synthetic/project-{index:02}")))
        .collect();
    let (quick, cx) = open_quick_view(projects, cx);
    quick.update_in(cx, |quick, window, cx| {
        quick.open_picker(Picker::Project, window, cx)
    });
    cx.run_until_parked();
    for _ in 0..25 {
        cx.simulate_keystrokes("down");
    }
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let list = cx.debug_bounds("quick-projects").expect("the project list");
    let row = cx
        .debug_bounds("quick-project-25")
        .expect("the highlighted project is drawn");
    assert!(
        row.top() >= list.top() && row.bottom() <= list.bottom(),
        "{row:?} lies inside the list {list:?}"
    );
}

#[gpui::test]
fn tab_reaches_the_attachment_rows_and_enter_takes_a_screenshot(cx: &mut gpui::TestAppContext) {
    use crate::composer::test_keys::{activate, tab_to};
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let asked = Rc::new(std::cell::Cell::new(0));
    let counted = asked.clone();
    let host = quiet_host(Rc::new(move |_| {
        counted.set(counted.get() + 1);
        gpui::Task::ready(Ok(None))
    }));
    let (quick, cx) = cx.add_window_view(|_, cx| QuickComposer::new(host, cx));
    quick.update_in(cx, |quick, window, cx| {
        quick.shown(cx);
        quick.open_picker(Picker::Attachments, window, cx);
    });
    cx.run_until_parked();
    tab_to(super::attachments::CHOOSE_FILES, cx);
    tab_to(super::attachments::TAKE_SCREENSHOT, cx);
    activate("enter", cx);
    assert_eq!(
        asked.get(),
        1,
        "Enter on Take screenshot captures the screen"
    );
}

#[gpui::test]
fn the_quick_composer_draws_the_projects_chosen_identity(cx: &mut gpui::TestAppContext) {
    use minicode_app_client::rules::appearance::{ProjectFields, resolve_project_appearance};
    use minicode_connection::minicode_protocol::sessions::ProjectIdentity;

    let root = tempfile::tempdir().expect("isolated project images");
    let source = root.path().join("logo.svg");
    std::fs::write(&source, br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><path d="M0 0h8v8H0z"/></svg>"#).expect("synthetic logo");
    cx.update(|cx| {
        crate::settings::runtime::init(root.path(), cx);
        crate::project_appearance::logos::seed("/synthetic/with-logo", source, cx);
    });
    let drawn = |cwd: &str, identity: ProjectIdentity, cx: &mut gpui::TestAppContext| {
        let fields = ProjectFields {
            identity: Some(identity),
            mascot: Some("cat"),
            ..Default::default()
        };
        let quick = QuickProject {
            mark: resolve_project_appearance(cwd, fields).mark,
            ..project(cwd)
        };
        let (_, cx) = open_quick_view(vec![quick], cx);
        [
            "project-mark-logo",
            "project-mark-folder",
            "project-mark-mascot-cat",
        ]
        .into_iter()
        .filter(|selector| cx.debug_bounds(selector).is_some())
        .collect::<Vec<_>>()
    };
    assert_eq!(
        drawn("/synthetic/with-logo", ProjectIdentity::Logo, cx),
        ["project-mark-logo"]
    );
    assert_eq!(
        drawn("/synthetic/plain", ProjectIdentity::Logo, cx),
        ["project-mark-folder"]
    );
    assert_eq!(
        drawn("/synthetic/with-logo", ProjectIdentity::None, cx),
        ["project-mark-folder"]
    );
    assert_eq!(
        drawn("/synthetic/plain", ProjectIdentity::Mascot, cx),
        ["project-mark-mascot-cat"]
    );
}

#[gpui::test]
async fn the_popup_retries_ssh_on_focus_and_visibility_and_releases_each_closed_window(
    cx: &mut gpui::TestAppContext,
) {
    use std::cell::{Cell, RefCell};
    use std::sync::Arc;

    use gpui::{AppContext, IntoElement, Render, WindowVisibility};
    use minicode_connection::connectivity::{Signal, SignalSource, install_with_source};
    use minicode_connection::link::ConnectInfo;
    use minicode_connection::machines::Machines;
    use minicode_connection::minicode_client::{ClientOptions, Observed};

    struct Owner;
    impl Render for Owner {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            gpui::div()
        }
    }
    #[derive(Default)]
    struct Signals {
        sender: RefCell<Option<futures::channel::mpsc::UnboundedSender<Signal>>>,
        stopped: Rc<Cell<usize>>,
    }
    impl SignalSource for Signals {
        fn subscribe(
            &self,
            sender: futures::channel::mpsc::UnboundedSender<Signal>,
            _: &mut gpui::App,
        ) -> Result<gpui::Subscription, String> {
            *self.sender.borrow_mut() = Some(sender);
            let stopped = self.stopped.clone();
            Ok(gpui::Subscription::new(move || {
                stopped.set(stopped.get() + 1)
            }))
        }
    }
    cx.executor().allow_parking();
    cx.disable_accessibility();
    cx.skip_drawing();
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let runtime = minicode_connection::runtime().expect("connection runtime");
    let server = crate::support::serve("demo");
    let (sent, mut count) = tokio::sync::watch::channel(0usize);
    let options = ClientOptions {
        observer: Some(Arc::new(move |frame| {
            if let Observed::Sent(frame) = frame {
                let frame: serde_json::Value = serde_json::from_str(frame).expect("wire frame");
                if frame["method"] == "machines.retry" {
                    assert!(frame.get("env").is_none(), "the primary owns SSH retries");
                    assert_eq!(frame["params"], serde_json::json!({}));
                    sent.send_modify(|count| *count += 1);
                }
            }
        })),
        ..crate::app::client_options()
    };
    let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options));
    let machine = cx.update(|cx| {
        crate::machine::Machine::local(
            machines.clone(),
            Arc::new(ConnectInfo {
                url: server.url,
                ticket: server.ticket,
            }),
            cx,
        )
    });
    let mut host = quiet_host(Rc::new(|_| gpui::Task::ready(Ok(None))));
    host.machine = Rc::new(move |env, _| {
        assert!(env.is_none());
        Some(machine.clone())
    });
    cx.update(|cx| panel::install(host, false, cx));
    let owner = cx.add_window(|_, _| Owner);
    let signals = Signals::default();
    let mut expected = 0;
    for close_directly in [false, true] {
        let binding = owner
            .update(cx, |_, window, cx| {
                install_with_source(&machines, &signals, window, cx).expect("synthetic source")
            })
            .expect("owner window");
        cx.update(panel::show);
        let popup = cx
            .update(|cx| {
                cx.windows()
                    .into_iter()
                    .find_map(|window| window.downcast::<QuickComposer>())
            })
            .expect("popup window");
        drop(binding);
        cx.run_until_parked();
        owner
            .update(cx, |_, window, _| window.activate_window())
            .expect("activate owner");
        for visible in [false, true, false] {
            if visible {
                cx.simulate_window_visibility_change(popup.into(), WindowVisibility::Hidden);
                cx.simulate_window_visibility_change(popup.into(), WindowVisibility::Visible);
            } else {
                owner
                    .update(cx, |_, window, _| window.activate_window())
                    .expect("leave popup");
                popup
                    .update(cx, |_, window, _| window.activate_window())
                    .expect("focus popup");
            }
            expected += 1;
            let observed = {
                let _runtime = runtime.enter();
                tokio::time::timeout(
                    crate::support::flow::WAIT,
                    count.wait_for(|count| *count >= expected),
                )
            };
            assert_eq!(
                *observed
                    .await
                    .expect("popup sends a retry hint")
                    .expect("wire observer"),
                expected
            );
        }
        if close_directly {
            popup
                .update(cx, |_, window, _| window.remove_window())
                .expect("close popup");
        } else {
            cx.update(panel::hide);
        }
        cx.run_until_parked();
        assert!(!cx.update(|cx| panel::is_shown(cx)));
        assert!(
            signals
                .sender
                .borrow()
                .as_ref()
                .expect("source")
                .is_closed()
        );
        assert_eq!(signals.stopped.get(), if close_directly { 2 } else { 1 });
        assert_eq!(*count.borrow(), expected);
    }
}
