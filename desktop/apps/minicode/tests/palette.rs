use gpui::{
    AppContext, Context, FocusHandle, Focusable, IntoElement, Render, TestAppContext, Window, div,
    prelude::*,
};
use minicode_native::device::DeviceSettings;
use minicode_native::settings::appearance::normalize_scale;
use minicode_native::shortcuts::Invoke;
use minicode_native::shortcuts::Shortcuts;

#[test]
fn a_rebound_chord_persists_and_the_old_chord_stops_resolving() {
    let root = tempfile::tempdir().expect("isolated preferences");
    let mut settings = DeviceSettings::load(root.path());
    let defaults = vec![("App: Settings".into(), "cmd-,".into())];
    let mut shortcuts = Shortcuts::load(defaults.clone(), &settings).expect("load");
    assert_eq!(shortcuts.resolve("cmd-,"), Some("App: Settings"));
    shortcuts
        .rebind("App: Settings", Some("cmd-alt-,".into()), &mut settings)
        .expect("rebind");
    let again = Shortcuts::load(defaults, &DeviceSettings::load(root.path())).expect("reload");
    assert_eq!(again.resolve("cmd-,"), None);
    assert_eq!(again.resolve("cmd-alt-,"), Some("App: Settings"));
}

#[test]
fn recording_a_claimed_chord_keeps_the_old_binding() {
    let root = tempfile::tempdir().expect("isolated preferences");
    let mut settings = DeviceSettings::load(root.path());
    let mut shortcuts = Shortcuts::load(
        vec![
            ("App: Settings".into(), "cmd-,".into()),
            ("App: Search".into(), "cmd-k".into()),
        ],
        &settings,
    )
    .expect("load");
    assert!(
        shortcuts
            .rebind("App: Settings", Some("cmd-k".into()), &mut settings)
            .is_err()
    );
    assert_eq!(shortcuts.resolve("cmd-,"), Some("App: Settings"));
}

#[test]
fn zoom_stops_at_the_maximum() {
    assert_eq!(normalize_scale(2.1), 2.);
    assert_eq!(normalize_scale(0.4), 0.5);
}

#[test]
fn utf16_search_positions_highlight_complete_utf8_characters() {
    assert_eq!(
        minicode_native::palette::utf16_highlights("a😀é", &[2, 3]),
        vec![1..5, 5..7]
    );
}

#[test]
fn search_recency_bonus_expires_after_the_react_week_window() {
    let week = 7 * 24 * 60 * 60 * 1000;
    assert_eq!(minicode_native::palette::recency_bonus(1, 1), 24);
    assert_eq!(minicode_native::palette::recency_bonus(1, week / 2 + 1), 12);
    assert_eq!(minicode_native::palette::recency_bonus(1, week + 1), 0);
    assert_eq!(minicode_native::palette::recency_bonus(0, week), 0);
}

#[gpui::test]
fn typing_a_query_does_not_hide_a_failed_file_index(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("connection runtime without sockets");
    let model = cx.new(|cx| {
        let machines = cx.new(|_| {
            minicode_connection::machines::Machines::new(
                runtime.handle().clone(),
                minicode_native::app::client_options(),
            )
        });
        minicode_native::palette::PaletteSearch::new(
            minicode_native::machine::Machine {
                machines,
                id: minicode_connection::machines::MachineId::local(),
            },
            String::new(),
            Vec::new(),
            Vec::new(),
            cx,
        )
    });
    model.update(cx, |model, cx| {
        model.error = Some("File index unavailable".into());
        model.query_content("needle".into(), cx);
    });
    assert_eq!(
        model.read_with(cx, |model, _| model.error.clone()),
        Some("File index unavailable".into())
    );
}

#[gpui::test]
fn clicking_a_search_scope_persists_it_and_keeps_typing_in_the_query(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated scope settings");
    let runtime = minicode_connection::runtime().expect("connection runtime without sockets");
    cx.update(|cx| {
        minicode_native::settings::runtime::init(root.path(), cx);
        minicode_ui::field::bind_keys(cx);
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        let machines = cx.new(|_| {
            minicode_connection::machines::Machines::new(
                runtime.handle().clone(),
                minicode_native::app::client_options(),
            )
        });
        let machine = minicode_native::machine::Machine {
            machines,
            id: minicode_connection::machines::MachineId::local(),
        };
        let model = cx.new(|cx| {
            minicode_native::palette::PaletteSearch::new(
                machine,
                String::new(),
                Vec::new(),
                Vec::new(),
                cx,
            )
        });
        let view = minicode_native::palette::PaletteView::new(
            model,
            minicode_native::palette::Mode::All,
            cx,
        );
        window.focus(&view.focus_handle(cx), cx);
        view
    });
    cx.run_until_parked();
    for (id, expected) in [
        ("palette-scope-conversations", "conversations"),
        ("palette-scope-files", "files"),
        ("palette-scope-projects", "projects"),
        ("palette-scope-all", "all"),
    ] {
        minicode_launch::testing::render_frame(cx);
        let scope = cx.debug_bounds(id).expect("search scope").center();
        cx.simulate_click(scope, gpui::Modifiers::none());
        cx.run_until_parked();
        let saved = cx.read(|cx| {
            cx.global::<minicode_native::settings::runtime::SettingsRuntime>()
                .store
                .borrow()
                .get("minicode.searchScope.v1")
                .map(str::to_owned)
        });
        assert_eq!(saved.as_deref(), Some(expected));
    }
    cx.simulate_keystrokes("x");
    assert_eq!(
        view.read_with(cx, |view, cx| view
            .palette
            .read(cx)
            .field()
            .read(cx)
            .text()
            .to_owned()),
        "x"
    );
}

#[test]
fn every_shared_shortcut_has_a_native_action_and_keypad_zoom_keeps_its_alias() {
    for row in minicode_app_client::rules::app_shortcuts::app_keybindings() {
        assert!(
            minicode_native::shortcuts::ACTIONS.contains(&row.command.as_str()),
            "{}",
            row.command
        );
    }
    let shortcuts = Shortcuts::from_defaults(minicode_native::shortcuts::default_bindings());
    assert_eq!(shortcuts.resolve("cmd-+"), Some("View: Zoom In"));
}

#[test]
fn resetting_a_disabled_shortcut_restores_every_default_alias() {
    let root = tempfile::tempdir().expect("isolated preferences");
    let mut settings = DeviceSettings::load(root.path());
    let mut shortcuts = Shortcuts::from_defaults(minicode_native::shortcuts::default_bindings());
    shortcuts
        .rebind("View: Zoom In", None, &mut settings)
        .expect("disable");
    assert_eq!(shortcuts.resolve("cmd-+"), None);
    shortcuts
        .reset("View: Zoom In", &mut settings)
        .expect("reset");
    assert_eq!(shortcuts.resolve("cmd-+"), Some("View: Zoom In"));
    assert_eq!(shortcuts.resolve("cmd-="), Some("View: Zoom In"));
}

#[gpui::test]
fn the_command_palette_opens_on_the_command_prefix_and_offers_reload_minicode_alone_as_react_does(
    cx: &mut TestAppContext,
) {
    use minicode_native::palette::{Mode, PalettePicked, PaletteSearch, PaletteView, Picked};
    let runtime = minicode_connection::runtime().expect("connection runtime without sockets");
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = events.clone();
    cx.update(|cx| {
        minicode_native::settings::appearance::Preferences::default().apply(cx);
        minicode_ui::field::bind_keys(cx);
    });
    let (_, cx) = cx.add_window_view(|window, cx| {
        let machines = cx.new(|_| {
            minicode_connection::machines::Machines::new(
                runtime.handle().clone(),
                minicode_native::app::client_options(),
            )
        });
        let machine = minicode_native::machine::Machine {
            machines,
            id: minicode_connection::machines::MachineId::local(),
        };
        let model =
            cx.new(|cx| PaletteSearch::new(machine, String::new(), Vec::new(), Vec::new(), cx));
        let view = PaletteView::new(model, Mode::Commands, cx);
        cx.subscribe(&cx.entity(), move |_, _, event: &PalettePicked, _| {
            if let PalettePicked::Picked(Picked::Command(command)) = event {
                log.borrow_mut().push(command.clone());
            }
        })
        .detach();
        window.focus(&view.focus_handle(cx), cx);
        view
    });
    cx.simulate_a11y_activation();
    cx.update(|window, cx| {
        window.refresh();
        window.simulate_next_frame(cx);
    });
    let rows = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| {
            window.refresh();
            window.simulate_next_frame(cx);
        });
        cx.update(|window, _| {
            minicode_ui::a11y::Tree::read(window)
                .expect("the palette has an accessible tree")
                .controls()
                .into_iter()
                .filter(|control| control.role == "ListBoxOption")
                .map(|control| control.name)
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(rows(cx), ["Reload Minicode ⌘⇧R"]);
    cx.simulate_keystrokes("backspace");
    assert!(rows(cx).is_empty(), "{:?}", rows(cx));
    cx.simulate_input(">");
    assert_eq!(rows(cx), ["Reload Minicode ⌘⇧R"]);
    cx.simulate_keystrokes("enter");
    assert_eq!(events.borrow().as_slice(), ["View: Reload"]);
}

#[gpui::test]
fn settings_takes_focus_and_escape_dismisses_it(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated settings");
    cx.update(|cx| minicode_native::settings::runtime::init(root.path(), cx));
    let dismissed = std::rc::Rc::new(std::cell::Cell::new(0));
    let count = dismissed.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = minicode_native::settings::view::SettingsView::new(
            Vec::new(),
            std::rc::Rc::new(std::cell::RefCell::new(DeviceSettings::load(root.path()))),
            Shortcuts::from_defaults(minicode_native::shortcuts::default_bindings()),
            cx,
        );
        cx.subscribe(
            &cx.entity(),
            move |_, _, _: &minicode_native::settings::view::Dismiss, _| count.set(count.get() + 1),
        )
        .detach();
        window.focus(&view.focus_handle(cx), cx);
        view
    });
    cx.simulate_keystrokes("escape");
    assert_eq!(dismissed.get(), 1);
}

struct ShortcutProbe {
    focus: FocusHandle,
    invoked: Vec<String>,
}

impl Render for ShortcutProbe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context("Minicode")
            .track_focus(&self.focus)
            .on_action(
                cx.listener(|view, action: &Invoke, _, _| {
                    view.invoked.push(action.command.clone())
                }),
            )
    }
}

#[gpui::test]
fn a_live_rebind_removes_the_old_chord_from_gpuis_keymap(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated preferences");
    let mut settings = DeviceSettings::load(root.path());
    let mut shortcuts =
        Shortcuts::load(vec![("App: Settings".into(), "cmd-,".into())], &settings).expect("load");
    let (view, cx) = cx.add_window_view(|window, cx| {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        shortcuts.install(&shortcuts, cx);
        ShortcutProbe {
            focus,
            invoked: Vec::new(),
        }
    });
    cx.simulate_keystrokes("cmd-,");
    let old = shortcuts.clone();
    shortcuts
        .rebind("App: Settings", Some("cmd-alt-,".into()), &mut settings)
        .expect("rebind");
    cx.update(|_, cx| shortcuts.install(&old, cx));
    cx.simulate_keystrokes("cmd-, cmd-alt-,");
    assert_eq!(
        view.read_with(cx, |view, _| view.invoked.clone()),
        ["App: Settings", "App: Settings"]
    );
}
