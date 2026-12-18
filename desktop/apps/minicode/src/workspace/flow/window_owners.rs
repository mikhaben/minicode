use minicode_connection::link::ConnectInfo;

use super::*;
use crate::notifications::host::Effects;
use crate::offline::Shell;
use crate::support::serve;

#[gpui::test]
fn notification_delivery_and_the_quick_composer_follow_the_live_window_after_reload_and_close(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let data = tempfile::tempdir().expect("a temporary data root");
    let root = data.path().to_owned();
    let handle = runtime.handle().clone();
    let (first, vcx) = cx.add_window_view(|window, cx| {
        crate::settings::runtime::init(&root, cx);
        let machines = cx.new(|_| Machines::new(handle, crate::app::client_options()));
        let machine = Machine::local(machines, source, cx);
        crate::app::main_shell(
            crate::app::MainWindow {
                machine: Some(machine),
                data_root: root.clone(),
                screenshot: None,
                drive: None,
                glass: false,
                global_hotkey: false,
                notifications: Effects::silent(),
            },
            window,
            cx,
        )
    });
    let host = first
        .read_with(vcx, |shell, _| shell.notify.clone())
        .expect("the main window's notification host")
        .downgrade();
    let first_window = vcx.update(|window, _| window.window_handle());
    vcx.update(|_, cx| crate::window::open_new_window(cx));
    vcx.run_until_parked();
    let second = vcx
        .update(|_, cx| {
            cx.windows()
                .into_iter()
                .filter(|window| *window != first_window)
                .find_map(|window| window.downcast::<Shell>())
        })
        .expect("the second window");
    let second_host = vcx
        .update(|_, cx| second.update(cx, |shell, _, _| shell.notify.clone()))
        .expect("the second window is open");
    assert_eq!(
        second_host.map(|host| host.entity_id()),
        Some(host.entity_id()),
        "every window draws the one notification delivery"
    );

    vcx.update(|_, cx| {
        gpui::AnyWindowHandle::from(second)
            .update(cx, |_, window, cx| crate::window::reload(window, cx))
    })
    .expect("the second window reloads");
    vcx.run_until_parked();
    let reloaded =
        vcx.update(|_, cx| crate::window::workspace_in(second.into(), cx).expect("reloaded"));

    vcx.update(|window, _| window.remove_window());
    vcx.cx.run_until_parked();
    let host = host
        .upgrade()
        .expect("closing the first window keeps notification delivery");
    vcx.cx.update(|cx| {
        second
            .update(cx, |_, window, _| window.activate_window())
            .expect("the second window is open")
    });
    vcx.cx.run_until_parked();
    vcx.cx.update(|cx| {
        assert_eq!(
            host.read(cx)
                .workspace(cx)
                .map(|workspace| workspace.entity_id()),
            Some(reloaded.entity_id()),
            "delivery reads the reloaded window's workspace"
        );
        assert!(
            host.read(cx).focused(),
            "activity in the second window counts as focus"
        );
        assert_eq!(
            crate::window::current(cx).map(|(window, _)| window),
            Some(second.into()),
            "the Quick Composer resolves the window that is still open"
        );
    });
}
