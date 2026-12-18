use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{Modifiers, MouseButton, point};
use minicode_connection::link::{
    ConnectInfo, ConnectRefusal, InfoError, InfoFuture, RefusalReason,
};
use minicode_connection::loopback_port;
use minicode_connection::minicode_protocol::terminals::{TerminalRef, TerminalsKill};

use super::journeys::{SAVED, restored, transcript_has, until_drawn};
use super::*;
use crate::offline::Shell;
use crate::support::proxy::Proxy;
use crate::window::state::MAIN;

const DEMO_TERMINAL: &str = "terminal-demo";

struct Service {
    info: ConnectInfo,
    stopped: AtomicBool,
}

impl ConnectInfoSource for Service {
    fn connect_info(&self) -> InfoFuture {
        let answer = if self.stopped.load(Ordering::SeqCst) {
            Err(InfoError::Refused(ConnectRefusal {
                reason: RefusalReason::Stopped,
                message: "Minicode is stopped.".into(),
            }))
        } else {
            Ok(self.info.clone())
        };
        Box::pin(async move { answer })
    }
}

struct Mounted<'a> {
    flow: Flow<'a>,
    shell: Entity<Shell>,
    service: Arc<Service>,
    proxy: Proxy,
    runtime: tokio::runtime::Runtime,
    _server: crate::support::MockServer,
}

fn mounted(cx: &mut TestAppContext) -> Option<Mounted<'_>> {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let proxy = runtime.block_on(Proxy::start(loopback_port(&server.url).expect("mock port")));
    let service = Arc::new(Service {
        info: ConnectInfo {
            url: proxy.url(),
            ticket: server.ticket.clone(),
        },
        stopped: AtomicBool::new(false),
    });
    cx.executor().allow_parking();
    let (options, sent) = observed(crate::app::client_options());
    let data = tempfile::tempdir().expect("a temporary data root");
    let root = data.path().to_owned();
    let handle = runtime.handle().clone();
    let source: Arc<dyn ConnectInfoSource> = service.clone();
    let (shell, vcx) = cx.add_window_view(|window, cx| {
        let machines = cx.new(|_| Machines::new(handle, options));
        let machine = Machine::local(machines, source, cx);
        let workspace = crate::app::workspace_for(Some(machine.clone()), &root, false, cx);
        crate::window::watch(&workspace, MAIN, window, cx);
        Shell::new(Some(machine), workspace, cx)
    });
    let workspace = shell.read_with(vcx, |shell, _| shell.workspace.clone());
    let mut flow = Flow {
        workspace,
        cx: vcx,
        sent,
        data,
    };
    restored(&mut flow);
    Some(Mounted {
        flow,
        shell,
        service,
        proxy,
        runtime,
        _server: server,
    })
}

fn offline(shell: &Entity<Shell>, cx: &App) -> bool {
    shell
        .read(cx)
        .offline
        .as_ref()
        .is_some_and(|offline| offline.read(cx).failure(cx).is_some())
}

fn through_the_offline_screen(mounted: &mut Mounted) {
    let Mounted {
        flow,
        shell,
        service,
        proxy,
        runtime,
        ..
    } = mounted;
    service.stopped.store(true, Ordering::SeqCst);
    runtime.block_on(proxy.sever());
    let stopped = shell.clone();
    flow.until("the offline screen shows", move |_, cx| {
        offline(&stopped, cx).then_some(())
    });
    service.stopped.store(false, Ordering::SeqCst);
    let machine = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace.machine.clone().expect("the local machine")
    });
    flow.cx.update(|_, cx| machine.reconnect(cx));
    let started = shell.clone();
    flow.until("the workspace comes back", move |workspace, cx| {
        (!offline(&started, cx) && workspace.link_open()).then_some(())
    });
}

fn dock(flow: &mut Flow) -> Option<(minicode_app_client::rules::workspace_tabs::DockSide, i64)> {
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace.terminals().read(cx).shown()
    })
}

#[gpui::test]
fn lays_the_workspace_out_again_when_the_offline_screen_gives_way(cx: &mut TestAppContext) {
    let Some(mut mounted) = mounted(cx) else {
        return;
    };
    for _ in 0..2 {
        mounted.flow.call::<TerminalsKill>(TerminalRef {
            app: None,
            terminal_id: DEMO_TERMINAL.into(),
        });
    }
    mounted
        .flow
        .until("the project has no dock", |workspace, cx| {
            workspace
                .terminals()
                .read(cx)
                .shown()
                .is_none()
                .then_some(())
        });
    until_drawn(&mut mounted.flow, "title-tabs-tab-0");
    through_the_offline_screen(&mut mounted);
    let flow = &mut mounted.flow;
    until_drawn(flow, "title-tabs-tab-0");
    assert_eq!(dock(flow), None, "no dock appears across the reconnect");
    flow.until("the conversation shows again", |workspace, cx| {
        (workspace.decks.active_session() == Some(SAVED)
            && transcript_has(workspace, cx, "Review minicode change 6"))
        .then_some(())
    });
}

#[gpui::test]
fn lays_the_dock_out_again_after_the_offline_screen_cut_a_resize_short(cx: &mut TestAppContext) {
    let Some(mut mounted) = mounted(cx) else {
        return;
    };
    let flow = &mut mounted.flow;
    flow.until("the project's dock shows", |workspace, cx| {
        workspace.terminals().read(cx).shown().map(|_| ())
    });
    let (side, size) = dock(flow).expect("the dock");
    let sash = until_drawn(flow, "terminal-sash");
    let start = sash.center();
    flow.cx
        .simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    flow.cx.simulate_mouse_move(
        point(start.x, start.y - gpui::px(6.)),
        Some(MouseButton::Left),
        Modifiers::none(),
    );
    flow.cx.simulate_mouse_move(
        point(start.x, start.y - gpui::px(50.)),
        Some(MouseButton::Left),
        Modifiers::none(),
    );
    flow.until("the drag grows the dock", |workspace, cx| {
        (workspace.terminals().read(cx).shown() == Some((side, size + 50))).then_some(())
    });
    through_the_offline_screen(&mut mounted);
    let flow = &mut mounted.flow;
    until_drawn(flow, "terminal-sash");
    assert_eq!(
        dock(flow),
        Some((side, size)),
        "the cut-short resize is dropped"
    );
}
