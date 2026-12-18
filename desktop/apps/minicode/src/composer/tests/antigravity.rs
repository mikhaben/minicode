use super::pill_footer::{click, controls, every_control_inside_the_footer, sized};
use super::*;
use crate::access_picker::ACCESS_PICKER;
use crate::model_picker::{MODEL_BUTTON, MODEL_CARD, MODEL_NAME};
use crate::usage_footer::{RunningTerminal, UsageFooter};
use minicode_app_client::rules::models::ModelCatalogState;
use minicode_app_client::rules::new_chat::NewChatChoice;
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::sessions::{HostModelCatalog, RuntimeMode};
use minicode_connection::model_catalogs::ModelCatalogs;
use minicode_ui::a11y::Control;

const NEON: &str = "antigravity:gemini-4-neon";
const WIDE: f32 = 970.;
const INTERMEDIATE: f32 = 640.;
const NARROW: f32 =
    crate::composer::footer::NARROWEST_CONVERSATION - 2. * crate::session_view::COMPOSER_INSET;
const AGY: HarnessId = HarnessId::new("antigravity");

fn follow_neon(input: &Entity<Composer>, cx: &mut App) {
    let catalog: HostModelCatalog = serde_json::from_value(serde_json::json!({
        "models": {"antigravity": [{"id": NEON, "harness": AGY, "name": "Gemini 4 Neon"}]},
        "errors": {}
    }))
    .expect("a catalog");
    let machine = input.read(cx).machine.clone();
    ModelCatalogs::shared(cx).update(cx, |catalogs, cx| {
        catalogs.set_state(
            &machine.machines,
            &machine.id,
            Some("p"),
            ModelCatalogState::default()
                .read(AGY, &catalog)
                .expect("catalog contains the Antigravity offer"),
            cx,
        );
    });
    let status = cx.new(|cx| {
        let mut status = UsageFooter::new(Rc::new(|_, _, _| {}), cx);
        crate::usage_footer::tests::show_google_usage(&mut status, cx);
        status.set_terminals(
            [
                ("dev", "pnpm run dev --filter minicode --watch"),
                ("check", "pnpm check"),
            ]
            .into_iter()
            .map(|(id, process)| RunningTerminal {
                id: id.into(),
                process: process.into(),
                cwd: "/synthetic".into(),
                label: "synthetic".into(),
            })
            .collect(),
            false,
            true,
            true,
            cx,
        );
        status
    });
    input.update(cx, |input, cx| {
        input.show_status(status, cx);
        input.follow_start(
            Some("p".into()),
            &NewChatChoice {
                harness: AGY,
                model: NEON.into(),
                model_settings: Default::default(),
            },
            RuntimeMode::FullAccess,
            cx,
        );
    });
}

#[gpui::test]
fn antigravity_drafts_and_sessions_restore_labels_after_compacting(cx: &mut TestAppContext) {
    cx.update(minicode_ui::menu::bind_keys);
    let (host, cx) = open(None, cx);
    let input = composer(&host, cx);
    cx.update(|_, cx| follow_neon(&input, cx));
    cx.run_until_parked();
    sized(&host, WIDE, cx);
    check_antigravity_footer("Full access", Some(false), cx);
    sized(&host, INTERMEDIATE, cx);
    check_antigravity_footer("Full access", None, cx);
    sized(&host, NARROW, cx);
    check_antigravity_footer("Full access", Some(true), cx);
    click(MODEL_BUTTON, cx);
    assert!(cx.debug_bounds(MODEL_CARD).is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    click("footer-provider-usage", cx);
    assert!(cx.debug_bounds("provider-usage-card").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    click("footer-running-terminals", cx);
    assert!(cx.debug_bounds("running-terminals-menu-items").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();

    click(ACCESS_PICKER, cx);
    click("access-mode-Auto-accept edits", cx);
    let choice = events(&host, cx)
        .into_iter()
        .find_map(|event| match event {
            ComposerEvent::DraftStart(pick, RuntimeMode::AutoAcceptEdits) if pick.model == NEON => {
                Some(pick)
            }
            _ => None,
        })
        .expect("the draft requests Auto-accept edits for Neon");
    input.update(cx, |input, cx| {
        input.follow_start(Some("p".into()), &choice, RuntimeMode::AutoAcceptEdits, cx);
    });
    sized(&host, WIDE, cx);
    check_antigravity_footer("Auto-accept edits", Some(false), cx);

    input.update(cx, |input, cx| input.follow_session(&neon_session(), cx));
    for (width, compact) in [
        (WIDE, Some(false)),
        (NARROW, Some(true)),
        (WIDE, Some(false)),
    ] {
        sized(&host, width, cx);
        check_antigravity_footer("Auto-accept edits", compact, cx);
    }
}

fn neon_session() -> HostSession {
    host_session(
        false,
        serde_json::json!({
            "harness": AGY, "model": NEON, "runtimeMode": "auto-accept-edits",
            "blocks": [{"id": "u", "role": "user", "text": "Started"}]
        }),
    )
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen Antigravity composer; set FOOTER_CAPTURE_OUT"]
fn capture_antigravity_composer_widths() {
    let out = std::path::PathBuf::from(std::env::var("FOOTER_CAPTURE_OUT").expect("output path"));
    std::fs::create_dir_all(&out).expect("capture directory");
    for (name, width) in [
        ("wide", WIDE),
        ("intermediate", INTERMEDIATE),
        ("narrow", NARROW),
    ] {
        capture_antigravity(&out, name, width);
    }
}

#[cfg(target_os = "macos")]
fn capture_antigravity(out: &std::path::Path, name: &str, width: f32) {
    use minicode_launch::{Action, headless::Capture};
    use minicode_ui::locator::Find;

    let runtime = minicode_connection::runtime().expect("runtime");
    let root = tempfile::tempdir().expect("isolated settings");
    let mut capture = Capture::new(minicode_ui::IconAssets);
    capture.app().update(|cx| {
        crate::settings::runtime::init(root.path(), cx);
        minicode_ui::screenshot::enter_capture_mode(cx);
        minicode_ui::locator::start_locating(cx);
    });
    let handle = runtime.handle().clone();
    let shown = Rc::new(std::cell::RefCell::new(None));
    let drawn = shown.clone();
    capture.open(gpui::WindowAppearance::Dark, move |_, cx| {
        let machines = cx.new(|_| Machines::new(handle, crate::app::client_options()));
        let machine = Machine {
            machines,
            id: MachineId::local(),
        };
        let composer = cx.new(|cx| Composer::new(None, false, machine, cx));
        follow_neon(&composer, cx);
        *drawn.borrow_mut() = Some(composer.clone());
        Host {
            composer,
            events: Vec::new(),
            width: px(width),
        }
    });
    capture.settle("Antigravity draft");
    capture.save_png(&out.join(format!("antigravity-draft-{name}.png")));
    let composer = shown.borrow().clone().expect("capture composer");
    capture.app().update(|cx| {
        composer.update(cx, |composer, cx| {
            composer.follow_session(&neon_session(), cx)
        });
    });
    capture.settle("Antigravity session");
    capture.save_png(&out.join(format!("antigravity-session-{name}.png")));
    capture
        .replay(
            "Antigravity permission menu",
            vec![Action::Click(Find::Id(ACCESS_PICKER.into()))],
        )
        .expect("the permission menu opens");
    capture.settle("Antigravity permission menu");
    capture.save_png(&out.join(format!("antigravity-permission-menu-{name}.png")));
    if name == "wide" {
        capture
            .replay(
                "Antigravity quota details",
                vec![
                    Action::Key(gpui::Keystroke::parse("escape").expect("Escape key")),
                    Action::Click(Find::Id("footer-provider-usage".into())),
                ],
            )
            .expect("the full quota details open");
        capture.settle("Antigravity quota details");
        capture.save_png(&out.join("antigravity-quota-details.png"));
    }
}
fn check_antigravity_footer(access: &str, compact: Option<bool>, cx: &mut VisualTestContext) {
    let footer = cx
        .debug_bounds(crate::composer::footer::COMPOSER_FOOTER)
        .expect("composer footer");
    assert_eq!(
        footer.size.height,
        px(crate::composer::footer::PLAIN_HEIGHT),
        "footer stays on one row: {footer:?}"
    );
    every_control_inside_the_footer(
        &[
            MODEL_BUTTON,
            ACCESS_PICKER,
            "footer-provider-usage",
            "footer-running-terminals",
        ],
        cx,
    );
    if let Some(compact) = compact {
        for id in [
            MODEL_NAME,
            "access-picker-label",
            "footer-terminal-label",
            "footer-usage-windows",
        ] {
            assert_eq!(cx.debug_bounds(id).is_none(), compact, "{id}");
        }
    }
    let drawn = controls(cx);
    assert!(
        drawn.contains(&Control::new("Button", "Gemini 4 Neon")),
        "{drawn:?}"
    );
    assert!(
        drawn.contains(&Control::new("Button", &format!("Access: {access}"))),
        "{drawn:?}"
    );
    for label in ["Antigravity usage details", "Running terminals"] {
        assert!(drawn.contains(&Control::new("Button", label)), "{drawn:?}");
    }
}
