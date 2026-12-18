use super::*;
use gpui::{AppContext, TestAppContext};
use minicode_connection::machines::{MachineId, Machines};

fn row(due_at: i64) -> SessionReminder {
    SessionReminder {
        session_id: "synthetic".into(),
        due_at,
        fired_at: None,
        title: "Reminder".into(),
        harness: minicode_connection::minicode_protocol::HarnessId::new("claude"),
        cwd: "/synthetic".into(),
    }
}

#[gpui::test]
fn capture_reminder_time_comes_from_the_daemons_fired_metadata(cx: &mut TestAppContext) {
    cx.update(minicode_ui::screenshot::enter_capture_mode);
    let view = cx.new(|cx| {
        Reminders::new(
            None,
            None,
            std::rc::Rc::new(|_, _, _| {}),
            std::rc::Rc::new(|_, _| {}),
            cx,
        )
    });
    view.update(cx, |view, cx| {
        let mut reminder = row(100);
        reminder.fired_at = Some(reminder.due_at);
        view.take(Ok(vec![reminder]), cx);
        assert_eq!(view.now(cx), 100);
    });
}

#[gpui::test]
fn a_changed_due_time_closes_the_stale_snooze_menu_and_failed_reads_keep_the_last_list(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("synthetic runtime");
    let machines =
        cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    let machine = Machine {
        machines,
        id: MachineId::local(),
    };
    let view = cx.new(|cx| {
        Reminders::new(
            Some(machine),
            None,
            std::rc::Rc::new(|_, _, _| {}),
            std::rc::Rc::new(|_, _| {}),
            cx,
        )
    });
    view.update(cx, |view, cx| {
        view.take(Ok(vec![row(10)]), cx);
        view.snooze = Some(("synthetic".into(), 10));
        view.take(Ok(vec![row(20)]), cx);
        assert!(view.snooze.is_none());
        view.take(Err("machine disconnected".into()), cx);
        assert_eq!(view.listed(), [row(20)]);
        assert!(view.visible(cx));
    });
}

#[gpui::test]
fn dismissing_a_banner_sends_its_original_due_time_instead_of_clearing_a_replacement(
    cx: &mut TestAppContext,
) {
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    let (view, visual) = cx.add_window_view(|_, cx| {
        Reminders::new(
            Some(fixture.machine.clone()),
            None,
            std::rc::Rc::new(|_, _, _| {}),
            std::rc::Rc::new(|_, _| {}),
            cx,
        )
    });
    view.update_in(visual, |view, window, cx| {
        view.clear(row(123), window.window_handle(), cx)
    });
    crate::settings::flow_tests::until(cx, "stale-safe reminder clear", |_| {
        !fixture.calls("reminders.clear").is_empty()
    });
    let call = fixture
        .calls("reminders.clear")
        .pop()
        .expect("clear request");
    assert_eq!(call["params"]["sessionId"], "synthetic");
    assert_eq!(call["params"]["expectedDueAt"], 123);
}
