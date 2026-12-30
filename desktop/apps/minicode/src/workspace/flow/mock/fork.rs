use gpui::{Modifiers, point, px};
use minicode_ui::locator::{Find, find, located, start_locating};

use super::journeys::{demo_flow, restored};
use super::*;
use crate::scope::unscoped;

#[gpui::test]
fn session_menu_forks_an_idle_chat_and_opens_the_fork_tab(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let source = "session-3".to_owned();
    flow.open(&source);
    flow.cx.update(|_, cx| start_locating(cx));
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.open_session_menu(&source, point(px(80.), px(80.)), cx)
    });
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    minicode_launch::testing::render_frame(flow.cx);
    let fork = flow.cx.read(|cx| {
        find(located(cx), &Find::Label("Fork chat".into()), None)
            .expect("the session menu shows Fork chat")
            .bounds
    });
    flow.cx.simulate_click(fork.center(), Modifiers::none());
    flow.cx.run_until_parked();
    flow.until_sent_with(
        "\"method\":\"sessions.fork\"",
        &[&format!("\"sessionId\":\"{}\"", unscoped(&source).1)],
    );
    let forked = flow.until("the forked chat opens as the active tab", |workspace, _| {
        let active = workspace.decks.active_session()?;
        (active != source).then(|| active.to_owned())
    });
    flow.until(
        "the forked row carries the (fork) suffix",
        |workspace, _| {
            workspace
                .summary_of(&forked)
                .filter(|row| row.title.ends_with(" (fork)"))
                .map(|_| ())
        },
    );
    assert!(
        flow.workspace.read_with(flow.cx, |workspace, _| workspace
            .summary_of(&source)
            .is_some()),
        "the original conversation stays untouched"
    );
}

#[gpui::test]
fn session_menu_disables_fork_on_a_waiting_chat_and_palette_offers_fork_only_when_ready(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let waiting = "session-rich".to_owned();
    flow.open(&waiting);
    assert_eq!(
        flow.workspace
            .read_with(flow.cx, |workspace, cx| workspace.fork_state(&waiting, cx)),
        crate::workspace::session_menu::fork::ForkState::Disabled
    );
    assert!(
        !flow.workspace.read_with(flow.cx, |workspace, cx| {
            workspace.can_fork_active_session(cx)
        }),
        "command palette hides Fork chat when active session waits on input"
    );

    let idle = "session-3".to_owned();
    flow.open(&idle);
    assert!(
        flow.workspace.read_with(flow.cx, |workspace, cx| workspace
            .can_fork_active_session(cx)),
        "command palette offers Fork chat on an idle non-empty conversation"
    );
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.invoke(
            &crate::shortcuts::Invoke {
                command: "Session: Fork".into(),
            },
            window,
            cx,
        )
    });
    flow.until_sent_with(
        "\"method\":\"sessions.fork\"",
        &[&format!("\"sessionId\":\"{}\"", unscoped(&idle).1)],
    );
    flow.until("palette Fork chat opens the new fork", |workspace, _| {
        let active = workspace.decks.active_session()?;
        (active != idle).then_some(())
    });
}
