use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AppContext, Context, Entity, FocusHandle, Focusable, IntoElement, KeyDownEvent, ParentElement,
    Render, TestAppContext, VisualTestContext, Window, div,
};
use minicode_ui::a11y::Tree;

use super::*;
use crate::composer::PLACEHOLDER;
use crate::settings::keybindings::KeybindingsPage;
use crate::settings::runtime::SettingsRuntime;
use crate::shortcuts::{FOCUS_CHAT_COMMAND, STORAGE_KEY, shortcut_label};

fn primary_chord(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("cmd-{key}")
    } else {
        format!("ctrl-{key}")
    }
}

fn default_hint() -> String {
    format!("{} to focus chat", shortcut_label(&primary_chord("l")))
}

fn send_chord(cx: &mut VisualTestContext, chord: &str) {
    cx.simulate_keystrokes(chord);
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse(chord).expect("valid keystroke"),
    });
    cx.run_until_parked();
}

fn field_placeholder(field: &Entity<minicode_ui::Field>, cx: &mut VisualTestContext) -> String {
    cx.update(|window, cx| field.read(cx).displayed_placeholder(window).to_owned())
}

fn field_focused(field: &Entity<minicode_ui::Field>, cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| field.focus_handle(cx).is_focused(window))
}

#[gpui::test]
fn focus_chat_placeholder_and_dispatch_on_session_feed_and_draft(cx: &mut TestAppContext) {
    let (fixture, view, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    let composer = view.read_with(cx, |view, _| view.composer().clone());
    let field = composer.read_with(cx, |composer, _| composer.field().clone());
    let sent = Rc::new(Cell::new(0usize));
    let sent_count = sent.clone();
    cx.update(|_, cx| {
        cx.subscribe(&composer, move |_, event, _| {
            if matches!(event, crate::composer::ComposerEvent::Send { .. }) {
                sent_count.set(sent_count.get() + 1);
            }
        })
        .detach();
    });

    cx.simulate_a11y_activation();
    let feed_focus = view.read_with(cx, |view, _| view.pane_focus().clone());
    cx.update(|window, cx| {
        window.activate_window();
        window.focus(&feed_focus, cx);
    });
    cx.run_until_parked();

    assert!(!field_focused(&field, cx));
    assert_eq!(field_placeholder(&field, cx), default_hint());
    let a11y_label = cx
        .update(|window, _| Tree::read(window))
        .expect("accessible frame")
        .controls()
        .into_iter()
        .find(|control| control.role == "MultilineTextInput")
        .map(|control| control.name);
    assert_eq!(
        a11y_label.as_deref(),
        Some(PLACEHOLDER.trim_end()),
        "focus hint must never change the composer field's accessible label"
    );

    send_chord(cx, &primary_chord("l"));
    assert!(
        field_focused(&field, cx),
        "hotkey must focus active session composer"
    );
    assert_eq!(
        field_placeholder(&field, cx),
        PLACEHOLDER,
        "focused normal composer must restore its original placeholder"
    );
    assert_eq!(
        field.read_with(cx, |field, _| field.text().to_owned()),
        "",
        "trigger chord must not insert any character"
    );
    assert_eq!(sent.get(), 0, "trigger chord must not submit");

    cx.simulate_input("hello");
    cx.run_until_parked();
    assert_eq!(
        field.read_with(cx, |field, _| field.text().to_owned()),
        "hello"
    );
    field.update(cx, |field, cx| field.select_range(1..4, cx));
    cx.run_until_parked();

    send_chord(cx, &primary_chord("l"));
    assert!(field_focused(&field, cx));
    assert_eq!(
        field.read_with(cx, |field, _| field.text().to_owned()),
        "hello"
    );
    assert_eq!(
        field.read_with(cx, |field, _| field.selection().range.clone()),
        1..4
    );
    assert_eq!(sent.get(), 0);

    cx.update(|window, cx| window.focus(&feed_focus, cx));
    cx.run_until_parked();
    assert!(!field_focused(&field, cx));

    send_chord(cx, &primary_chord("l"));
    assert!(field_focused(&field, cx));
    assert_eq!(
        field.read_with(cx, |field, _| field.text().to_owned()),
        "hello",
        "focusing from the feed must preserve draft text"
    );
    assert_eq!(
        field.read_with(cx, |field, _| field.selection().range.clone()),
        1..4,
        "focusing from the feed must preserve cursor and selection"
    );
    assert_eq!(sent.get(), 0);

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx);
    });
    cx.run_until_parked();
    let draft = workspace.read_with(cx, |workspace, _| {
        workspace
            .new_session_draft()
            .expect("new session draft")
            .clone()
    });
    let draft_field = draft.read_with(cx, |draft, cx| draft.composer().read(cx).field().clone());
    let workspace_focus = workspace.read_with(cx, |workspace, _| workspace.focus.clone());
    cx.update(|window, cx| window.focus(&workspace_focus, cx));
    cx.run_until_parked();
    assert!(!field_focused(&draft_field, cx));
    assert_eq!(
        field_placeholder(&draft_field, cx),
        default_hint(),
        "empty unfocused draft composer must show the focus hint"
    );

    send_chord(cx, &primary_chord("l"));
    assert!(
        field_focused(&draft_field, cx),
        "hotkey must focus active draft composer"
    );
    assert_eq!(field_placeholder(&draft_field, cx), PLACEHOLDER);
    cx.simulate_input("draft");
    cx.run_until_parked();
    assert_eq!(
        draft_field.read_with(cx, |field, _| field.text().to_owned()),
        "draft"
    );
}

#[gpui::test]
fn focus_chat_settings_keybindings_rebind_disable_reset_search_and_conflict(
    cx: &mut TestAppContext,
) {
    let (fixture, view, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    let field = view.read_with(cx, |view, cx| view.composer().read(cx).field().clone());
    let feed_focus = view.read_with(cx, |view, _| view.pane_focus().clone());
    cx.update(|window, cx| {
        window.activate_window();
        window.focus(&feed_focus, cx);
    });
    cx.run_until_parked();
    assert_eq!(field_placeholder(&field, cx), default_hint());

    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let page =
        cx.new(|cx| KeybindingsPage::new(runtime.shortcuts.clone(), runtime.store.clone(), cx));
    cx.update(|_, cx| {
        cx.subscribe(
            &page,
            |_, change: &crate::settings::keybindings::Changed, cx| {
                let runtime = cx.global::<SettingsRuntime>().clone();
                change.0.install(&runtime.shortcuts, cx);
                cx.set_global(SettingsRuntime {
                    shortcuts: change.0.clone(),
                    ..runtime
                });
            },
        )
        .detach();
    });

    page.update(cx, |page, cx| {
        page.filter
            .update(cx, |filter, cx| filter.set_text("Focus Chat", cx));
    });
    cx.run_until_parked();
    assert_eq!(
        page.read_with(cx, |page, _| page
            .shortcuts
            .chord(FOCUS_CHAT_COMMAND)
            .map(str::to_owned)),
        Some("cmd-l".to_owned())
    );

    let conflict_with_search = page.read_with(cx, |page, _| {
        page.shortcuts.conflict(
            FOCUS_CHAT_COMMAND,
            &gpui::Keystroke::parse("cmd-k").expect("cmd-k"),
        )
    });
    assert_eq!(conflict_with_search, Some("App: Search"));
    let conflict_from_other = page.read_with(cx, |page, _| {
        page.shortcuts.conflict(
            "App: Search",
            &gpui::Keystroke::parse("cmd-l").expect("cmd-l"),
        )
    });
    assert_eq!(conflict_from_other, Some(FOCUS_CHAT_COMMAND));

    page.update(cx, |page, cx| {
        page.rebind(FOCUS_CHAT_COMMAND, Some("alt-shift-k".into()), cx);
    });
    cx.run_until_parked();
    assert_eq!(page.read_with(cx, |page, _| page.error.clone()), None);
    assert!(
        runtime
            .store
            .borrow()
            .get(STORAGE_KEY)
            .is_some_and(
                |saved| saved.contains(FOCUS_CHAT_COMMAND) && saved.contains("alt-shift-k")
            ),
        "rebound Focus Chat shortcut must persist in device keybindings"
    );
    let expected_rebound = format!("{} to focus chat", shortcut_label("alt-shift-k"));
    assert_eq!(
        field_placeholder(&field, cx),
        expected_rebound,
        "placeholder must update immediately on rebind"
    );

    send_chord(cx, &primary_chord("l"));
    assert!(
        !field_focused(&field, cx),
        "old default chord must stop focusing once rebound"
    );
    send_chord(cx, "alt-shift-k");
    assert!(
        field_focused(&field, cx),
        "rebound chord must focus active composer"
    );
    cx.simulate_input("ok");
    cx.run_until_parked();
    assert_eq!(
        field.read_with(cx, |field, _| field.text().to_owned()),
        "ok"
    );

    field.update(cx, |field, cx| field.set_text("", cx));
    cx.update(|window, cx| window.focus(&feed_focus, cx));
    cx.run_until_parked();

    page.update(cx, |page, cx| page.rebind(FOCUS_CHAT_COMMAND, None, cx));
    cx.run_until_parked();
    assert_eq!(
        field_placeholder(&field, cx),
        PLACEHOLDER,
        "disabling Focus Chat must remove the hotkey hint"
    );
    send_chord(cx, "alt-shift-k");
    send_chord(cx, &primary_chord("l"));
    assert!(
        !field_focused(&field, cx),
        "disabled Focus Chat must not focus composer"
    );

    page.update(cx, |page, cx| {
        page.shortcuts
            .reset(FOCUS_CHAT_COMMAND, &mut runtime.store.borrow_mut())
            .expect("reset");
        let next = page.shortcuts.clone();
        let current = cx.global::<SettingsRuntime>().clone();
        next.install(&current.shortcuts, cx);
        cx.set_global(SettingsRuntime {
            shortcuts: next,
            ..current
        });
    });
    cx.run_until_parked();
    assert_eq!(field_placeholder(&field, cx), default_hint());
    send_chord(cx, &primary_chord("l"));
    assert!(field_focused(&field, cx));
    drop(workspace);
}

#[gpui::test]
fn focus_chat_works_beside_overview_but_not_behind_it(cx: &mut TestAppContext) {
    let (fixture, view, cx) = mounted(cx);
    let (feed, field) = view.read_with(cx, |view, cx| {
        (
            view.pane_focus().clone(),
            view.composer().read(cx).field().clone(),
        )
    });
    let overview = fixture
        .workspace()
        .read_with(cx, |workspace, _| workspace.overview.clone());
    overview.update(cx, |overview, cx| overview.toggle(cx));
    for (width, beside) in [(1600., true), (800., false)] {
        cx.simulate_resize(gpui::size(px(width), px(800.)));
        cx.update(|window, cx| {
            window.activate_window();
            window.focus(&feed, cx);
        });
        cx.run_until_parked();
        assert!(overview.read_with(cx, |overview, _| overview.is_open()));
        send_chord(cx, &primary_chord("l"));
        assert_eq!(field_focused(&field, cx), beside, "width {width}");
    }
}

#[gpui::test]
fn focus_chat_preserves_other_inputs_modals_special_states_and_native_contexts(
    cx: &mut TestAppContext,
) {
    let (fixture, view, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    let composer = view.read_with(cx, |view, _| view.composer().clone());
    let field = composer.read_with(cx, |composer, _| composer.field().clone());
    let feed_focus = view.read_with(cx, |view, _| view.pane_focus().clone());
    cx.update(|window, cx| {
        window.activate_window();
        window.focus(&feed_focus, cx);
    });
    cx.run_until_parked();

    view.update_in(cx, |view, window, cx| view.open_find(window, cx));
    cx.run_until_parked();
    let find_field = view.read_with(cx, |view, _| view.find().field.clone());
    assert!(field_focused(&find_field, cx));
    send_chord(cx, &primary_chord("l"));
    assert!(
        field_focused(&find_field, cx) && !field_focused(&field, cx),
        "Focus Chat must not steal focus from the transcript find input"
    );
    view.update_in(cx, |view, window, cx| view.close_find(window, cx));
    cx.update(|window, cx| window.focus(&feed_focus, cx));
    cx.run_until_parked();

    send_chord(cx, &primary_chord("k"));
    assert!(
        workspace.read_with(cx, |workspace, cx| !workspace
            .overlays
            .read(cx)
            .layers()
            .is_empty()),
        "search modal overlay is open"
    );
    send_chord(cx, &primary_chord("l"));
    assert!(
        !field_focused(&field, cx),
        "Focus Chat must not focus composer while a modal overlay is open"
    );
    send_chord(cx, "escape");
    cx.update(|window, cx| window.focus(&feed_focus, cx));
    cx.run_until_parked();

    composer.update(cx, |composer, cx| composer.set_loading(true, cx));
    cx.run_until_parked();
    assert_eq!(
        field_placeholder(&field, cx),
        PLACEHOLDER,
        "disabled composer keeps original placeholder"
    );
    send_chord(cx, &primary_chord("l"));
    assert!(
        !field_focused(&field, cx),
        "Focus Chat must not focus a disabled composer"
    );
    composer.update(cx, |composer, cx| composer.set_loading(false, cx));
    cx.run_until_parked();

    composer.update(cx, |composer, cx| composer.set_editing(true, cx));
    cx.run_until_parked();
    assert_eq!(
        field_placeholder(&field, cx),
        PLACEHOLDER,
        "editing composer state must suppress the focus chat hint"
    );
    composer.update(cx, |composer, cx| composer.set_editing(false, cx));
    cx.run_until_parked();
    assert_eq!(field_placeholder(&field, cx), default_hint());

    for context in ["Terminal", "CodeEditor", "QuickComposer"] {
        struct ContextHost {
            workspace: Entity<Workspace>,
            context: &'static str,
            focus: FocusHandle,
            received: Rc<Cell<usize>>,
        }

        impl Render for ContextHost {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let received = self.received.clone();
                div()
                    .key_context("Minicode")
                    .on_action({
                        let workspace = self.workspace.clone();
                        move |action: &crate::shortcuts::Invoke, window, cx| {
                            workspace.update(cx, |workspace, cx| {
                                workspace.dispatched(action, window, cx)
                            });
                        }
                    })
                    .child(
                        div()
                            .key_context(self.context)
                            .track_focus(&self.focus)
                            .on_key_down(move |event: &KeyDownEvent, _, _| {
                                if event.keystroke.key == "l" && event.keystroke.modifiers.control {
                                    received.set(received.get() + 1);
                                }
                            }),
                    )
            }
        }

        let received = Rc::new(Cell::new(0usize));
        let sink = received.clone();
        let ws = workspace.clone();
        let (host, child_cx) = cx.add_window_view(move |window, cx| {
            let focus = cx.focus_handle();
            window.activate_window();
            window.focus(&focus, cx);
            ContextHost {
                workspace: ws,
                context,
                focus,
                received: sink,
            }
        });
        child_cx.run_until_parked();
        send_chord(child_cx, "ctrl-l");
        assert_eq!(
            received.get(),
            1,
            "ctrl-l inside {context} must propagate to {context} instead of focusing chat"
        );
        drop(host);
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen Metal capture; set FOCUS_CHAT_CAPTURE_OUT"]
fn capture_focus_chat_placeholder() {
    use gpui::px;
    use minicode_launch::headless::Capture;
    use std::path::PathBuf;

    let out = PathBuf::from(std::env::var("FOCUS_CHAT_CAPTURE_OUT").expect("output directory"));
    std::fs::create_dir_all(&out).expect("capture dir");
    let runtime = minicode_connection::runtime().expect("synthetic runtime");
    let root = tempfile::tempdir().expect("isolated settings");
    let mut capture = Capture::new(minicode_ui::IconAssets);
    capture.app().update(|cx| {
        crate::settings::runtime::init(root.path(), cx);
        minicode_ui::screenshot::enter_capture_mode(cx);
    });
    let machines = capture.app().update(|cx| {
        cx.new(|_| {
            minicode_connection::machines::Machines::new(
                runtime.handle().clone(),
                crate::app::client_options(),
            )
        })
    });
    let machine = crate::machine::Machine {
        machines,
        id: minicode_connection::machines::MachineId::local(),
    };
    struct ShotHost {
        composer: Entity<crate::composer::Composer>,
        other: FocusHandle,
    }
    impl Render for ShotHost {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .p(px(20.))
                .bg(minicode_ui::theme(cx).bg)
                .track_focus(&self.other)
                .flex()
                .flex_col()
                .justify_end()
                .child(self.composer.clone())
        }
    }
    let mounted = Rc::new(std::cell::RefCell::new(None));
    let saved = mounted.clone();
    capture.open(gpui::WindowAppearance::Dark, move |window, cx| {
        let composer = cx.new(|cx| crate::composer::Composer::new(None, false, machine, cx));
        let other = cx.focus_handle();
        *saved.borrow_mut() = Some((window.window_handle(), composer.clone(), other.clone()));
        ShotHost { composer, other }
    });
    let (window, composer, other) = mounted.borrow().clone().expect("host handles");
    capture
        .app()
        .update_window(window, |_, window, cx| window.focus(&other, cx))
        .expect("focus outside");
    capture.settle("unfocused");
    capture.save_png(&out.join("composer-unfocused.png"));

    let field_focus = capture
        .app()
        .update(|cx| composer.read(cx).focus_handle(cx));
    capture
        .app()
        .update_window(window, |_, window, cx| window.focus(&field_focus, cx))
        .expect("focus composer");
    capture.settle("focused");
    capture.save_png(&out.join("composer-focused.png"));
}
