#[path = "../../../crates/connection/tests/support/mod.rs"]
mod support;

use gpui::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, TestAppContext,
    Window, div, px,
};
use minicode_connection::machines::{MachineId, Machines};
use minicode_launch::testing::locate;
use minicode_native::machine::Machine;
use minicode_ui::locator::{self, Find, Target};

struct ComposerCapture {
    composer: Entity<minicode_native::composer::Composer>,
    access: Entity<minicode_native::access_picker::AccessPicker>,
}

impl Render for ComposerCapture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        locator::begin_frame(cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_end()
            .child(self.access.clone())
            .child(div().w(px(640.)).child(self.composer.clone()))
    }
}

#[gpui::test]
fn capture_clicks_open_access_and_machine_menus_not_their_closed_triggers(cx: &mut TestAppContext) {
    use minicode_native::composer::{ChoiceMachine, Composer};
    let runtime = minicode_connection::runtime().expect("runtime");
    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
        locator::start_locating(cx);
    });
    let local = ChoiceMachine {
        environment_id: "mock-local".into(),
        name: "demo".into(),
        local: true,
        icon: Some("laptop".into()),
        state: minicode_app_client::rules::machine_status::ConnectionState::Connected,
        line: None,
        trouble: false,
    };
    let (host, cx) = cx.add_window_view(|_, cx| {
        let machines = cx.new(|_| Machines::new(runtime.handle().clone(), support::options()));
        let composer = cx.new(|cx| {
            let mut composer = Composer::new(
                None,
                false,
                Machine {
                    machines,
                    id: MachineId::local(),
                },
                cx,
            );
            composer.follow_draft(
                Some("p".into()),
                "/synthetic/project".into(),
                "claude".into(),
                cx,
            );
            composer.set_machines(vec![local.clone()], cx);
            composer
        });
        let access = cx.new(|cx| {
            minicode_native::access_picker::AccessPicker::new(
                minicode_connection::minicode_protocol::sessions::RuntimeMode::Supervised,
                None,
                cx,
            )
        });
        ComposerCapture { composer, access }
    });
    cx.run_until_parked();
    let machine = Find::Id("composer-machine".into());
    assert!(
        locate(cx, &machine, None).is_none(),
        "a single machine has no chooser"
    );
    let composer = host.read_with(cx, |host, _| host.composer.clone());
    composer.update(cx, |composer, cx| {
        composer.set_machines(
            vec![
                local,
                ChoiceMachine {
                    environment_id: "mock-remote".into(),
                    name: "Gateway server".into(),
                    local: false,
                    icon: Some("desktop".into()),
                    state: minicode_app_client::rules::machine_status::ConnectionState::Connected,
                    line: None,
                    trouble: false,
                },
            ],
            cx,
        )
    });
    cx.run_until_parked();
    for (trigger, menu) in [
        (
            Find::Label("Supervised".into()),
            Find::Id("access-picker-menu".into()),
        ),
        (machine, Find::Id("composer-machine-menu-items".into())),
    ] {
        assert!(
            locate(cx, &menu, None).is_none(),
            "a closed trigger is not an opened menu"
        );
        let target = locate(cx, &trigger, Some(Target::Press)).unwrap_or_else(|| {
            panic!(
                "{trigger:?} must be clickable; drawn: {:?}",
                cx.read(|cx| locator::located(cx).to_vec())
            )
        });
        cx.update(|window, cx| locator::press(&target, window, cx));
        cx.run_until_parked();
        assert!(
            locate(cx, &menu, None).is_some(),
            "a real click opens the expected menu"
        );
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(
            locate(cx, &menu, None).is_none(),
            "dismissal removes the menu target"
        );
    }
}

#[gpui::test]
fn the_machine_chip_marks_logins_needing_attention_on_its_rows_and_notes_only_other_machines(
    cx: &mut TestAppContext,
) {
    use minicode_app_client::rules::machine_status::ConnectionState;
    use minicode_native::composer::{ChoiceMachine, Composer};
    let runtime = minicode_connection::runtime().expect("runtime");
    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
        locator::start_locating(cx);
    });
    let machines = |local_trouble: bool, remote_trouble: bool| {
        vec![
            ChoiceMachine {
                environment_id: "mock-local".into(),
                name: "demo".into(),
                local: true,
                icon: Some("laptop".into()),
                state: ConnectionState::Connected,
                line: None,
                trouble: local_trouble,
            },
            ChoiceMachine {
                environment_id: "mock-remote".into(),
                name: "Gateway server".into(),
                local: false,
                icon: Some("server".into()),
                state: ConnectionState::Connected,
                line: None,
                trouble: remote_trouble,
            },
        ]
    };
    let (host, cx) = cx.add_window_view(|_, cx| {
        let machines = cx.new(|_| Machines::new(runtime.handle().clone(), support::options()));
        let composer = cx.new(|cx| {
            let mut composer = Composer::new(
                None,
                false,
                Machine {
                    machines,
                    id: MachineId::local(),
                },
                cx,
            );
            composer.follow_draft(
                Some("p".into()),
                "/synthetic/project".into(),
                "claude".into(),
                cx,
            );
            composer
        });
        let access = cx.new(|cx| {
            minicode_native::access_picker::AccessPicker::new(
                minicode_connection::minicode_protocol::sessions::RuntimeMode::Supervised,
                None,
                cx,
            )
        });
        ComposerCapture { composer, access }
    });
    let composer = host.read_with(cx, |host, _| host.composer.clone());
    let show = |local_trouble, remote_trouble, cx: &mut gpui::VisualTestContext| {
        composer.update(cx, |composer, cx| {
            composer.set_machines(machines(local_trouble, remote_trouble), cx)
        });
        cx.run_until_parked();
    };

    show(false, false, cx);
    assert!(cx.debug_bounds("composer-machine-dot").is_some());
    assert!(cx.debug_bounds("composer-machine-note").is_none());

    show(true, false, cx);
    assert!(
        cx.debug_bounds("composer-machine-note").is_none(),
        "the picked machine's own trouble is not a note about other machines"
    );
    let trigger = locate(
        cx,
        &Find::Id("composer-machine".into()),
        Some(Target::Press),
    )
    .expect("the machine chip");
    cx.update(|window, cx| locator::press(&trigger, window, cx));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("composer-machine-menu-item-1-attention")
            .is_some()
    );
    assert!(
        cx.debug_bounds("composer-machine-menu-item-2-attention")
            .is_none()
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();

    show(false, true, cx);
    assert!(cx.debug_bounds("composer-machine-note").is_some());
    let trigger = locate(
        cx,
        &Find::Id("composer-machine".into()),
        Some(Target::Press),
    )
    .expect("the machine chip");
    assert_eq!(
        trigger.label.as_ref(),
        "Run on demo. Logins need attention on Gateway server"
    );
}

#[gpui::test]
fn capture_clicks_open_the_model_card_and_its_list_not_the_closed_button(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::sessions::HostSession;
    use minicode_native::composer::Composer;
    let runtime = minicode_connection::runtime().expect("runtime");
    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
        locator::start_locating(cx);
    });
    let machines = cx.new(|_| Machines::new(runtime.handle().clone(), support::options()));
    let catalog_machines = machines.clone();
    let (_host, cx) = cx.add_window_view(|_, cx| {
        let composer = cx.new(|cx| {
            let mut composer = Composer::new(None, false, Machine { machines, id: MachineId::local() }, cx);
            let session: HostSession = serde_json::from_value(serde_json::json!({
                "projectId": "p", "app": "minicode", "revision": 1, "status": "idle",
                "createdAt": 0, "updatedAt": 0, "session": {
                    "id": "s", "cwd": "/synthetic/project", "harness": "claude",
                    "model": "claude:opus", "modelSettings": {}, "runtimeMode": "supervised", "title": "Synthetic",
                    "blocks": [{ "id": "u", "role": "user", "text": "Started" }]
                }
            })).expect("synthetic session");
            composer.follow_session(&session, cx);
            composer
        });
        let access = cx.new(|cx| minicode_native::access_picker::AccessPicker::new(
            minicode_connection::minicode_protocol::sessions::RuntimeMode::Supervised, None, cx,
        ));
        ComposerCapture { composer, access }
    });
    cx.run_until_parked();
    publish_opus_catalog(&catalog_machines, cx);
    let plus = locate(cx, &Find::Id("composer-plus".into()), Some(Target::Press))
        .expect("add to message button");
    cx.update(|window, cx| locator::press(&plus, window, cx));
    cx.run_until_parked();
    let panel = cx.debug_bounds("composer-plus-menu").expect("plus panel");
    let first = cx.debug_bounds("composer-upload-file").expect("upload row");
    let last = cx
        .debug_bounds("composer-plus-operator")
        .expect("operator row");
    let middle = cx
        .debug_bounds("composer-plus-objective")
        .expect("objective row");
    let header = cx.debug_bounds("picker-header").expect("section header");
    let draft = cx.debug_bounds("composer-plus-draft").expect("draft row");
    assert_eq!(header.left(), first.left(), "header and row padding align");
    assert!(first.top() - panel.top() >= px(4.), "first row top inset");
    assert_eq!(draft.top() - first.bottom(), px(2.), "first row gap");
    assert_eq!(middle.top() - draft.bottom(), px(2.), "middle row gap");
    assert_eq!(last.top() - middle.bottom(), px(2.), "last row gap");
    assert_eq!(first.left() - panel.left(), px(4.), "first row left inset");
    assert_eq!(
        panel.right() - first.right(),
        px(4.),
        "first row right inset"
    );
    assert_eq!(last.left() - panel.left(), px(4.), "last row left inset");
    assert_eq!(panel.right() - last.right(), px(4.), "last row right inset");
    assert_eq!(
        panel.bottom() - last.bottom(),
        px(4.),
        "last row bottom inset"
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    let card = Find::Id("composer-model-card".into());
    let list = Find::Id("model-flyout".into());
    assert!(
        locate(cx, &card, None).is_none(),
        "a closed button must not satisfy the card expectation"
    );
    let button =
        locate(cx, &Find::Id("composer-model".into()), Some(Target::Press)).expect("model button");
    cx.update(|window, cx| locator::press(&button, window, cx));
    cx.run_until_parked();
    assert!(
        locate(cx, &card, None).is_some(),
        "the real button opens the card"
    );
    assert!(locate(cx, &list, None).is_none());
    let name = locate(
        cx,
        &Find::Id("composer-card-model".into()),
        Some(Target::Press),
    )
    .expect("card model name");
    cx.update(|window, cx| locator::press(&name, window, cx));
    cx.run_until_parked();
    assert!(
        locate(cx, &list, None).is_some(),
        "the model name opens the list beside the card"
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(
        locate(cx, &card, None).is_none() && locate(cx, &list, None).is_none(),
        "Escape removes the card and list targets"
    );
}

fn publish_opus_catalog(machines: &gpui::Entity<Machines>, cx: &mut gpui::VisualTestContext) {
    use minicode_app_client::rules::models::ModelCatalogState;
    use minicode_connection::minicode_protocol::HarnessId;
    use minicode_connection::minicode_protocol::sessions::HostModelCatalog;
    use minicode_connection::model_catalogs::ModelCatalogs;
    let catalog: HostModelCatalog = serde_json::from_value(serde_json::json!({
        "models": {"claude": [{
            "id": "claude:opus", "harness": "claude", "name": "Opus 5.5",
            "settings": [{"id": "effort", "label": "Effort", "kind": "select", "value": "high", "options": [
                {"value": "low", "label": "Low"}, {"value": "high", "label": "High"}
            ]}]
        }]},
        "errors": {}
    }))
    .expect("a synthetic catalog");
    cx.update(|_, cx| {
        ModelCatalogs::shared(cx).update(cx, |catalogs, cx| {
            catalogs.set_state(
                machines,
                &MachineId::local(),
                Some("p"),
                ModelCatalogState::default()
                    .read(HarnessId::new("claude"), &catalog)
                    .expect("a read catalog"),
                cx,
            )
        })
    });
    cx.run_until_parked();
}

struct PromptCapture {
    history: minicode_native::prompt_history::PromptHistory,
    prompts: Vec<minicode_native::prompt_history::Prompt>,
}

impl PromptCapture {
    fn new() -> Self {
        Self {
            history: minicode_native::prompt_history::PromptHistory {
                open: true,
                ..Default::default()
            },
            prompts: (0..30).map(|index| minicode_native::prompt_history::Prompt {
                id: index.to_string(),
                label: format!("Prompt {index}: a long prompt that must truncate at the row's right padding without a scrollbar gutter"),
                row: Some(index),
            }).collect(),
        }
    }
}

impl Render for PromptCapture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *minicode_ui::theme(cx);
        div().size_full().bg(theme.bg).p(px(40.)).children(
            minicode_native::prompt_history::prompt_pill(
                &theme,
                &self.history,
                &self.prompts,
                0,
                std::rc::Rc::new(|_, _, _| {}),
                std::rc::Rc::new(|_, _, _| {}),
                cx,
            ),
        )
    }
}

#[gpui::test]
fn prompt_history_rows_keep_the_shared_inset_and_no_trailing_gutter(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_global(minicode_theme::derive_theme(
            &minicode_theme::DEFAULT_APPEARANCE,
        ));
        cx.set_reduce_motion(true);
    });
    let (_, cx) = cx.add_window_view(|_, _| PromptCapture::new());
    cx.run_until_parked();
    let panel = cx.debug_bounds("prompt-history-list").expect("prompt list");
    let first = cx
        .debug_bounds("prompt-history-row-0")
        .expect("first prompt");
    let second = cx
        .debug_bounds("prompt-history-row-1")
        .expect("second prompt");
    let text = cx
        .debug_bounds("prompt-history-text-0")
        .expect("prompt text");
    assert_eq!(first.left() - panel.left(), px(4.), "prompt left inset");
    assert_eq!(first.top() - panel.top(), px(4.), "prompt top inset");
    assert_eq!(panel.right() - first.right(), px(4.), "prompt right inset");
    assert_eq!(
        first.right() - text.right(),
        px(8.),
        "no space after text beyond row padding"
    );
    assert_eq!(second.top() - first.bottom(), px(2.), "prompt row gap");
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen prompt picker; set PICKER_CAPTURE_OUT to an isolated directory"]
fn capture_prompt_history_picker() {
    let out =
        std::path::PathBuf::from(std::env::var("PICKER_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("capture directory");
    let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
    capture.app().update(|cx| {
        cx.set_global(minicode_theme::derive_theme(
            &minicode_theme::DEFAULT_APPEARANCE,
        ));
        minicode_ui::screenshot::enter_capture_mode(cx);
    });
    capture.open(gpui::WindowAppearance::Dark, |_, _| PromptCapture::new());
    capture.settle("prompt-history");
    capture.save_png(&out.join("prompt-history.png"));
}
