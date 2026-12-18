use std::time::Duration;

use minicode_app_client::rules::machine_status::{RECONNECT_GRACE_MS, connection_shown};
use minicode_connection::link::{HeldRetries, MachineStatus};

use super::journeys_deck::requests;
use super::*;
use crate::composer::Composer;
use crate::support::mock_fault::FaultControl;

const RETRY: &str = "machine-action-local";

fn drawn(flow: &mut Flow, selector: &'static str) -> bool {
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    flow.cx.debug_bounds(selector).is_some()
}

fn start_held<'a>(
    cx: &'a mut TestAppContext,
    handle: tokio::runtime::Handle,
    source: Arc<dyn ConnectInfoSource>,
    retries: Arc<HeldRetries>,
) -> Flow<'a> {
    cx.executor().allow_parking();
    let data = tempfile::tempdir().expect("a temporary data root");
    let (options, sent) = observed(crate::app::client_options());
    let mut settings = DeviceSettings::load(data.path());
    settings
        .set(device::UNDO_SEND, "false")
        .expect("the flow sends without the undo window");
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        let machines = cx.new(|_| {
            let mut machines = Machines::new(handle, options);
            machines.time_retries(retries);
            machines
        });
        let machine = Machine::local(machines, source, cx);
        Workspace::new(Some(machine), settings, None, None, false, cx)
    });
    Flow {
        workspace,
        cx,
        sent,
        data,
    }
}

fn reconnecting(workspace: &Workspace, cx: &App) -> Option<u32> {
    match workspace.machine.as_ref()?.status(cx)? {
        MachineStatus::Reconnecting { attempt, .. } => Some(attempt),
        _ => None,
    }
}

fn model_and_action(
    composer: &Entity<Composer>,
    cx: &App,
) -> Option<(String, ComposerPrimaryAction)> {
    let composer = composer.read(cx);
    let model = composer.model_picker()?.read(cx).current(cx).id;
    Some((model, composer.primary_action(cx)))
}

#[gpui::test]
fn a_catalog_reconnect_keeps_the_bound_chat_and_new_draft_model_controls(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let control = FaultControl::open(runtime.handle(), &server);
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let retries = Arc::new(HeldRetries::default());
    let mut flow = start_held(cx, runtime.handle().clone(), source, retries.clone());
    let session = flow.first_idle();
    flow.open(&session);
    let bound = flow
        .view()
        .read_with(flow.cx, |view, _| view.composer().clone());
    bound.update(flow.cx, |composer, cx| composer.set_text("Bound text", cx));
    let bound_before = flow.until("the bound model can send", |_, cx| {
        model_and_action(&bound, cx).filter(|(_, action)| *action == ComposerPrimaryAction::Send)
    });
    assert!(drawn(&mut flow, "composer-model"));

    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx)
    });
    let draft = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace
            .new_session_draft()
            .expect("a draft")
            .read(cx)
            .composer()
            .clone()
    });
    draft.update(flow.cx, |composer, cx| composer.set_text("Draft text", cx));
    let draft_before = flow.until("the draft model can send", |_, cx| {
        model_and_action(&draft, cx).filter(|(_, action)| *action == ComposerPrimaryAction::Send)
    });
    assert!(drawn(&mut flow, "composer-model"));

    control.send(serde_json::json!({ "action": "hold", "method": "models.list" }));
    control.drop_link();
    flow.until("the link is reconnecting", |workspace, cx| {
        reconnecting(workspace, cx)
    });
    let stable = |flow: &mut Flow| {
        assert!(drawn(flow, "composer-model"));
        assert_eq!(
            flow.cx.read(|cx| model_and_action(&draft, cx)),
            Some(draft_before.clone())
        );
        assert_eq!(
            flow.cx.read(|cx| model_and_action(&bound, cx)),
            Some(bound_before.clone())
        );
    };
    stable(&mut flow);
    let reads = requests(&flow.sent, "models.list").len();
    let sent = flow.sent.clone();
    control.release_link();
    retries.release();
    flow.until(
        "the reopened link asks for a fresh catalog",
        |workspace, _| {
            (workspace.link_open() && requests(&sent, "models.list").len() > reads).then_some(())
        },
    );
    stable(&mut flow);
    control.send(serde_json::json!({ "action": "release", "method": "models.list" }));
}

#[gpui::test]
fn a_dropped_link_offers_retry_past_its_grace_and_retry_dials_once_then_release_reconnects(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let control = FaultControl::open(runtime.handle(), &server);
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let retries = Arc::new(HeldRetries::default());
    let mut flow = start_held(cx, runtime.handle().clone(), source, retries.clone());
    flow.until("the machine connects", |workspace, _| {
        workspace.link_open().then_some(())
    });
    control.drop_link();
    flow.until("the dropped link waits to redial", |workspace, cx| {
        reconnecting(workspace, cx).filter(|attempt| *attempt == 1)
    });
    flow.cx
        .executor()
        .advance_clock(Duration::from_millis(RECONNECT_GRACE_MS as u64));
    assert!(
        drawn(&mut flow, RETRY),
        "the notice offers Retry past the grace"
    );
    assert_eq!(control.refused_dials(), 0, "the held backoff dials nothing");
    let retry = flow.cx.debug_bounds(RETRY).expect("Retry");
    flow.cx
        .simulate_click(retry.center(), gpui::Modifiers::none());
    assert!(!drawn(&mut flow, RETRY), "Retry restarts the quiet grace");
    flow.until("the press's dial is refused", |workspace, cx| {
        reconnecting(workspace, cx).filter(|attempt| *attempt == 2)
    });
    assert_eq!(control.release_link(), 1, "one press dials once");
    retries.release();
    flow.until("the machine reconnects", |workspace, _| {
        workspace.link_open().then_some(())
    });
}

#[gpui::test]
fn a_held_notice_does_not_hold_back_what_the_open_link_can_run(cx: &mut TestAppContext) {
    use crate::workspace::menu_bar::{BarEntry, BarMenu};

    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let control = FaultControl::open(runtime.handle(), &server);
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let retries = Arc::new(HeldRetries::default());
    let mut flow = start_held(cx, runtime.handle().clone(), source, retries.clone());
    flow.until("this computer's logins are watched", |workspace, _| {
        (workspace.link_open() && workspace.watches_accounts(None)).then_some(())
    });
    control.drop_link();
    flow.until("the dropped link waits to redial", |workspace, cx| {
        reconnecting(workspace, cx).filter(|attempt| *attempt == 1)
    });
    flow.cx
        .executor()
        .advance_clock(Duration::from_millis(2_000));
    flow.cx.run_until_parked();
    flow.workspace.read_with(flow.cx, |workspace, _| {
        assert!(
            connection_shown(&workspace.shown_connection),
            "the notice shows at 2,000 ms"
        );
        assert!(
            !workspace.watches_accounts(None),
            "a down link watches no logins"
        );
    });
    flow.cx.executor().advance_clock(Duration::from_millis(200));
    control.release_link();
    retries.release();
    flow.until("the link opens at 2,200 ms", |workspace, _| {
        workspace.link_open().then_some(())
    });
    flow.cx.executor().advance_clock(Duration::from_millis(100));
    flow.cx.run_until_parked();
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        assert!(
            connection_shown(&workspace.shown_connection),
            "at 2,300 ms the notice is still drawn"
        );
        assert!(
            workspace.watches_accounts(None),
            "at 2,300 ms the open link already watches this computer's logins"
        );
        assert!(
            workspace
                .bar_entries(BarMenu::Terminal, cx)
                .iter()
                .any(|entry| matches!(
                    entry,
                    BarEntry::Item {
                        label: "New Terminal",
                        disabled: false,
                        ..
                    }
                )),
            "at 2,300 ms the open link already enables New Terminal"
        );
    });
}
