use super::*;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use minicode_connection::link::{ConnectInfo, MachineStatus};
use minicode_connection::machines::Machines;
use minicode_connection::minicode_protocol::workspace::{FilesWriteText, WriteTextParams};

fn until(
    cx: &mut VisualTestContext,
    state: &str,
    mut ready: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        if ready(cx) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{state} arrives within 20 seconds"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn write(machine: &Machine, path: &str, width: u32, cx: &mut VisualTestContext) {
    let content = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="10"><rect width="{width}" height="10"/></svg>"#
    );
    let task = cx.update(|_, cx| {
        machine.request::<FilesWriteText>(
            WriteTextParams {
                path: path.into(),
                content,
                expected: None,
            },
            cx,
        )
    });
    let written = std::rc::Rc::new(std::cell::Cell::new(false));
    let done = written.clone();
    cx.spawn(async move |_| {
        task.await.expect("synthetic external image write");
        done.set(true);
    })
    .detach();
    until(cx, "external write receipt", |_| written.get());
}

fn aspect_ratio(file: &Entity<ImageFile>, cx: &VisualTestContext) -> Option<f32> {
    file.read_with(cx, |file, _| match file.load() {
        Load::Ready { image, .. } => Some(image.width / image.height),
        _ => None,
    })
}

#[gpui::test]
fn a_local_image_reloads_external_bytes_without_a_focus_change(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let runtime = minicode_connection::runtime().expect("mock runtime");
    let server = minicode_app_core::testing::support::serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    cx.update(|cx| {
        cx.set_global(minicode_theme::derive_theme(
            &minicode_theme::DEFAULT_APPEARANCE,
        ))
    });
    let path = "/Users/demo/code/minicode/external.svg";
    let (file, cx) = cx.add_window_view(|window, cx| {
        let machines = cx.new(|_| {
            Machines::new(
                runtime.handle().clone(),
                minicode_app_core::client_options::client_options(),
            )
        });
        let machine = Machine::local(machines, source, cx);
        ImageFile::new(
            path.into(),
            "/Users/demo/code/minicode".into(),
            machine,
            true,
            window,
            cx,
        )
    });
    cx.update(|window, _| window.activate_window());
    let machine = file.read_with(cx, |file, _| file.machine.clone());
    until(cx, "mock machine opens", |cx| {
        cx.read(|cx| matches!(machine.status(cx), Some(MachineStatus::Open { .. })))
    });
    write(&machine, path, 10, cx);
    file.update(cx, |file, cx| file.reload(cx));
    until(cx, "initial square image", |cx| {
        aspect_ratio(&file, cx) == Some(1.)
    });
    write(&machine, path, 37, cx);
    assert_eq!(aspect_ratio(&file, cx), Some(1.));
    cx.executor().advance_clock(crate::watch::POLL_INTERVAL);
    until(cx, "external image aspect 37 by 10", |cx| {
        aspect_ratio(&file, cx).is_some_and(|ratio| (ratio - 3.7).abs() <= f32::EPSILON * 3.7)
    });
}
