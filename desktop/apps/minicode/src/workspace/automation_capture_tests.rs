use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyWindowHandle, AppContext, Context, Entity, IntoElement, Render, Window, WindowAppearance,
};
use minicode_connection::link::ConnectInfo;
use minicode_connection::machines::Machines;
use minicode_launch::Screenshot;
use minicode_launch::headless::Capture;
use minicode_launch::parity::parse_actions;

use super::*;
use crate::app::{MainWindow, client_options, main_shell};
use crate::machine::Machine;
use crate::support;

struct Root(Entity<crate::offline::Shell>);

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.0.clone()
    }
}

struct Shots {
    capture: Capture,
    window: AnyWindowHandle,
    workspace: Entity<Workspace>,
    out: PathBuf,
    failed: Vec<String>,
    _server: support::MockServer,
    _runtime: tokio::runtime::Runtime,
    _data: tempfile::TempDir,
}

impl Shots {
    fn frames(&mut self) {
        self.capture.settle("automation capture");
    }

    fn with(&mut self, act: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>)) {
        let workspace = self.workspace.clone();
        self.capture
            .app()
            .update_window(self.window, |_, window, cx| {
                workspace.update(cx, |workspace, cx| act(workspace, window, cx))
            })
            .expect("the capture window is open");
        self.frames();
    }

    fn act(&mut self, name: &str, actions: &str) -> bool {
        let actions = parse_actions(actions).expect("capture actions");
        match self.capture.replay(name, actions) {
            Ok(()) => {
                self.frames();
                true
            }
            Err(failure) => {
                self.failed.push(format!("{name}: {failure:?}"));
                false
            }
        }
    }

    fn save(&mut self, name: &str) {
        let workspace = self.workspace.clone();
        self.capture.app().update(|cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.cards = Workspace::new_notice_cards(None, cx)
            })
        });
        self.frames();
        self.capture.save_png(&self.out.join(format!("{name}.png")));
    }
}

fn open(out: &Path, scenario: &str) -> Shots {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = support::serve(scenario);
    let data = tempfile::tempdir().expect("an isolated data root");
    let state = "minicode-rail-demo";
    let parity = minicode_launch::parity_state(state).expect("the rail capture state");
    crate::device::seed_parity_settings(data.path(), &parity.storage).expect("synthetic settings");
    let mut capture = Capture::new(minicode_ui::IconAssets);
    capture
        .app()
        .update(|cx| crate::settings::runtime::init(data.path(), cx));
    let staged = Rc::new(Cell::new(false));
    let done = staged.clone();
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let handle = runtime.handle().clone();
    let data_root = data.path().to_owned();
    let shot = Screenshot {
        state: state.into(),
        out: out.join("stage.png"),
        actions: parse_actions(r#"[{"wait_id":"rail-new"}]"#).expect("rail readiness"),
    };
    let view = Rc::new(std::cell::RefCell::new(None));
    let opened = view.clone();
    capture.open(WindowAppearance::Dark, move |window, cx| {
        let machines = cx.new(|_| Machines::new(handle, client_options()));
        let machine = Machine::local(machines, source, cx);
        let shell = cx.new(|cx| {
            main_shell(
                MainWindow {
                    machine: Some(machine),
                    data_root,
                    screenshot: Some(shot),
                    drive: None,
                    glass: false,
                    global_hotkey: false,
                    notifications: crate::notifications::host::Effects::silent(),
                },
                window,
                cx,
            )
        });
        let workspace = shell.read(cx).workspace.clone();
        workspace.update(cx, |workspace, _| {
            workspace.when_staged(move |_, _| done.set(true));
        });
        *opened.borrow_mut() = Some(workspace);
        Root(shell)
    });
    capture.stage(&staged, state);
    capture.app().update(minicode_ui::locator::start_locating);
    let window = capture.app().update(|cx| cx.windows()[0]);
    let workspace = view.borrow().clone().expect("the staged workspace");
    Shots {
        capture,
        window,
        workspace,
        out: out.to_owned(),
        failed: Vec::new(),
        _server: server,
        _runtime: runtime,
        _data: data,
    }
}

fn automation(shots: &mut Shots, id: &'static str) {
    shots.with(move |workspace, window, cx| {
        workspace.open_automations(Some(id.to_owned()), window, cx)
    });
}

fn search(
    shots: &mut Shots,
    name: &str,
    query: &str,
    scope: Option<minicode_app_client::rules::app_search::SearchScope>,
) {
    shots.with(|workspace, window, cx| {
        workspace.open_palette(crate::palette::Mode::All, window, cx)
    });
    let typed = format!(r#"[{{"type":"{query}","into_id":"minicode-palette-search"}}]"#);
    if shots.act(name, &typed) {
        if let Some(scope) = scope {
            shots.with(move |workspace, _, cx| {
                let palette = workspace
                    .overlays
                    .read(cx)
                    .top()
                    .and_then(|layer| layer.clone().downcast::<crate::palette::PaletteView>().ok())
                    .expect("the open palette");
                palette.update(cx, |palette, cx| palette.set_scope(scope, cx));
            });
        }
        shots.save(name);
    }
    shots.act(&format!("{name}-close"), r#"[{"key":"escape"}]"#);
}

#[test]
#[ignore = "off-screen captures of every automation-delivery mock panel on the synthetic agents scenario; AUTOMATION_CAPTURE_OUT names the output directory"]
fn capture_automation_delivery_states() {
    let out = PathBuf::from(std::env::var("AUTOMATION_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("the capture directory");
    let mut shots = open(&out, "agents");
    shots.save("00-rail-dot-both");

    for (name, id) in [
        ("02-a1-target-deleted", "deps-upkeep"),
        ("03-a2-target-archived", "changelog"),
        ("05-a4-paused-target-back", "weekly-audit"),
    ] {
        automation(&mut shots, id);
        shots.save(name);
    }
    shots.save("21-rail-dot-failure");

    for (name, id) in [
        ("01-list-a7-failed-full-access", "nightly-triage"),
        ("04-a3-paused-after-failures", "flaky-tests"),
        ("22-second-failure", "build-watch"),
        ("06-a5-paused", "lint-sweep"),
        ("07-a8-scheduled", "morning-brief"),
        ("08-a9-on-event", "pr-review"),
        ("23-details-supervised-access", "deploy-check"),
    ] {
        automation(&mut shots, id);
        shots.save(name);
    }
    shots.save("24-rail-dot-none");

    automation(&mut shots, "deps-upkeep");
    if shots.act("fix", r#"[{"click_id":"banner-fix"}]"#) {
        shots.save("09-fix-lights-delivery");
    }

    automation(&mut shots, "nightly-triage");
    if shots.act("history", r#"[{"click_label":"Run history"}]"#) {
        shots.save("10-run-history");
    }

    automation(&mut shots, "lint-sweep");
    if shots.act("delete", r#"[{"click_id":"automation-delete"}]"#) {
        shots.save("11-delete-dialog");
        shots.act(
            "delete-cancel",
            r#"[{"click_id":"automation-delete-dialog-cancel"}]"#,
        );
    }

    if shots.act("plus", r#"[{"click_label":"New automation"}]"#) {
        shots.save("12-plus-menu");
        if shots.act("manual", r#"[{"click_label":"Manual"}]"#) {
            shots.save("14-new-automation-full-access");
            if shots.act(
                "access",
                r#"[{"click_id":"access-picker"},{"key":"up"},{"key":"up"},{"key":"up"},{"key":"enter"}]"#,
            ) {
                shots.save("25-new-automation-supervised-access");
            }
            if shots.act("select-chat", r#"[{"click_label":"Select chat"}]"#) {
                shots.save("15-new-select-chat");
            }
        }
    }

    shots.with(|workspace, window, cx| workspace.open_id("auto-release", window, cx));
    shots.save("16-session-result-two-failure-cards-and-approval-line");
    if shots.act(
        "composer-under-cards",
        r#"[{"type":"Why did @@","into_label":"Ask, build,"}]"#,
    ) {
        shots.save("26-mention-picker-with-two-cards");
        if shots.act(
            "pick-mention",
            r#"[{"key":"enter"},{"type":"fail three times in a row?","into_label":"Ask, build,"}]"#,
        ) {
            shots.save("27-mention-in-composer");
        }
    }
    if shots.act(
        "overview",
        r#"[{"click_label":"Show overview"},{"click_id":"overview-tab-automations"}]"#,
    ) {
        shots.save("17-overview-automations");
        shots.act("overview-close", r#"[{"click_id":"overview-close"}]"#);
    }

    shots.with(|workspace, window, cx| workspace.open_id("auto-run-triage", window, cx));
    shots.save("18-run-session");

    shots.with(|workspace, window, cx| workspace.open_id("auto-run-deploy", window, cx));
    shots.save("28-run-waits-on-approval");

    shots.with(|workspace, window, cx| workspace.open_id("auto-mention", window, cx));
    shots.save("29-mention-sent");

    shots.with(|workspace, window, cx| workspace.open_id("auto-mention-gone", window, cx));
    shots.save("30-mention-of-a-deleted-automation");

    search(&mut shots, "31-search", "triage", None);
    search(
        &mut shots,
        "32-search-in-automations",
        "re",
        Some(minicode_app_client::rules::app_search::SearchScope::Automations),
    );

    shots.with(|workspace, window, cx| workspace.open_id("auto-archived", window, cx));
    shots.save("19-archived-target-card-and-title-icon");

    shots.with(|workspace, window, cx| workspace.open_id("auto-release", window, cx));
    shots.with(|workspace, window, cx| {
        workspace.archive_sessions(vec!["auto-release".to_owned()], true, window, cx)
    });
    shots.save("20-e1-archive-confirm");

    assert!(
        shots.failed.is_empty(),
        "states not produced: {:#?}",
        shots.failed
    );
}

#[test]
#[ignore = "off-screen captures of a machine with no automations; AUTOMATION_CAPTURE_OUT names the output directory"]
fn capture_no_automations_states() {
    let out = PathBuf::from(std::env::var("AUTOMATION_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("the capture directory");
    let mut shots = open(&out, "empty");
    shots.with(|workspace, window, cx| workspace.open_automations(None, window, cx));
    shots.save("40-no-automations-list");
    search(&mut shots, "41-no-automations-search", "re", None);
    assert!(
        shots.failed.is_empty(),
        "states not produced: {:#?}",
        shots.failed
    );
}
