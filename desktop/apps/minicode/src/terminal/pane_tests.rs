use super::*;
use gpui::{AppContext, TestAppContext};
use minicode_app_client::rules::workspace_tabs::new_terminal_file;
use minicode_connection::machines::Machines;

const OSC_7_ELSEWHERE: &[u8] = b"\x1b]7;file:///work/elsewhere\x07";

#[gpui::test]
fn a_snapshot_replay_keeps_the_saved_title_and_live_output_renames_it(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let runtime = minicode_connection::runtime().expect("synthetic runtime");
    let machines =
        cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    let machine = Machine {
        machines,
        id: MachineId::local(),
    };
    let file = new_terminal_file("terminal".into(), "/work/minicode", Some("Terminal"), None);
    let pane = cx.new(|cx| TerminalPane::new(&file, machine, cx));
    let titles = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let seen = titles.clone();
    let _subscription = cx.update(|cx| {
        cx.subscribe(&pane, move |_, event: &PaneEvent, _| {
            let PaneEvent::Meta(patch) = event;
            seen.borrow_mut().extend(patch.title.clone());
        })
    });
    let snapshot: TerminalSnapshot = serde_json::from_value(serde_json::json!({
        "cols": 80, "rows": 24, "truncated": false, "end": OSC_7_ELSEWHERE.len(),
        "replayBytes": OSC_7_ELSEWHERE.len()
    }))
    .expect("synthetic snapshot");
    pane.update(cx, |pane, cx| {
        pane.receive(Incoming::Snapshot(snapshot), cx);
        pane.receive(Incoming::Replay(OSC_7_ELSEWHERE.to_vec()), cx);
    });
    cx.run_until_parked();
    assert!(
        titles.borrow().is_empty(),
        "a replayed directory report leaves the restored title: {:?}",
        titles.borrow()
    );
    pane.update(cx, |pane, cx| {
        pane.receive(Incoming::Output(OSC_7_ELSEWHERE.to_vec()), cx)
    });
    cx.run_until_parked();
    assert_eq!(*titles.borrow(), ["elsewhere"]);
}
