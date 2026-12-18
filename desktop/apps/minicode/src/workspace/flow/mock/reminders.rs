use super::journeys::{click, until_drawn};
use super::*;
use crate::support::serve_state;

const DUE_STATE: &str = "minicode-notice-due-reminder";

fn due_flow(cx: &mut TestAppContext) -> Option<super::journeys::Served<'_>> {
    cx.update(minicode_ui::screenshot::enter_capture_mode);
    let runtime = minicode_connection::runtime().expect("mock client runtime");
    let server = serve_state(DUE_STATE);
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let flow = start(cx, runtime.handle().clone(), source);
    Some((flow, server, runtime))
}

fn open_button(session: &str) -> &'static str {
    format!("reminder-open-{session}").leak()
}

fn due_session(flow: &mut Flow) -> String {
    let started = Instant::now();
    loop {
        flow.cx.update(|window, _| window.refresh());
        flow.cx.run_until_parked();
        let ids = flow.workspace.read_with(flow.cx, |workspace, _| {
            workspace
                .sessions
                .rows()
                .map(|row| row.id.clone())
                .collect::<Vec<_>>()
        });
        if let Some(id) = ids
            .into_iter()
            .find(|id| flow.cx.debug_bounds(open_button(id)).is_some())
        {
            return id;
        }
        assert!(
            started.elapsed() < WAIT,
            "no due reminder card within {WAIT:?}"
        );
        std::thread::sleep(POLL);
    }
}

fn until_gone(flow: &mut Flow, selector: &'static str) {
    let started = Instant::now();
    loop {
        flow.cx.update(|window, _| window.refresh());
        flow.cx.run_until_parked();
        if flow.cx.debug_bounds(selector).is_none() {
            return;
        }
        assert!(
            started.elapsed() < WAIT,
            "{selector} is still drawn after {WAIT:?}"
        );
        std::thread::sleep(POLL);
    }
}

#[gpui::test]
fn a_due_reminders_open_session_opens_it_and_clears_the_reminder(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = due_flow(cx) else {
        return;
    };
    let session = due_session(&mut flow);
    click(&mut flow, open_button(&session));
    flow.until_sent_as("reminders.clear", &session);
    flow.until("the reminder's session opens", |workspace, _| {
        (workspace.decks.active_session() == Some(session.as_str())).then_some(())
    });
    until_gone(&mut flow, open_button(&session));
}

#[gpui::test]
fn a_due_reminders_snooze_menu_sends_the_picked_time_and_closes(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = due_flow(cx) else {
        return;
    };
    let session = due_session(&mut flow);
    click(&mut flow, &format!("reminder-snooze-{session}"));
    until_drawn(&mut flow, "snooze-reminder-item-0");
    click(&mut flow, "snooze-reminder-item-0");
    flow.until_sent_as("reminders.set", &session);
    until_gone(&mut flow, "snooze-reminder-item-0");
}

#[gpui::test]
fn a_due_reminders_dismiss_clears_it(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = due_flow(cx) else {
        return;
    };
    let session = due_session(&mut flow);
    click(&mut flow, &format!("reminder-dismiss-{session}"));
    flow.until_sent_as("reminders.clear", &session);
    until_gone(&mut flow, open_button(&session));
}

#[gpui::test]
fn the_desktop_alerts_footer_opens_settings(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = due_flow(cx) else {
        return;
    };
    due_session(&mut flow);
    let data = tempfile::tempdir().expect("a settings root");
    flow.cx
        .update(|_, cx| crate::settings::runtime::init(data.path(), cx));
    click(&mut flow, "reminder-settings");
    flow.until("Settings opens", |workspace, _| {
        workspace.settings_view.as_ref().map(|_| ())
    });
}
