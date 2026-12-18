use gpui::Modifiers;
use minicode_ui::locator::Find;

use super::journeys::{SAVED, demo_flow, press_found, restored};
use super::*;

fn details_open(flow: &mut Flow) -> bool {
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace.usage_footer.read(cx).details_open()
    })
}

#[gpui::test]
fn the_usage_details_close_when_another_session_is_selected(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let other = flow.until("another idle session is listed", |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| row.id != SAVED && row.status == SessionStatus::Idle && !row.archived)
            .map(|row| row.id.clone())
    });
    press_found(&mut flow, Find::Id("footer-provider-usage".into()));
    assert!(details_open(&mut flow), "the chip opens its details");
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.select_card(&other, Modifiers::none(), window, cx)
    });
    flow.until("the other session is shown", |workspace, _| {
        (workspace.decks.active_session() == Some(other.as_str())).then_some(())
    });
    flow.cx.run_until_parked();
    assert!(
        !details_open(&mut flow),
        "the details of the session left behind do not cover the next one's composer"
    );
}

#[gpui::test]
fn the_usage_details_close_when_another_new_chat_tab_is_selected(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let projects: Vec<String> = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .sessions
            .projects()
            .iter()
            .take(2)
            .map(|project| project.cwd.clone())
            .collect()
    });
    let mut tabs = Vec::new();
    for project in projects {
        flow.workspace.update_in(flow.cx, |workspace, window, cx| {
            workspace.new_session(Some(project), window, cx)
        });
        let tab = flow.until("the new chat is ready", |workspace, cx| {
            let draft = workspace.new_session_draft()?;
            draft.read(cx).start()?;
            workspace.decks.active_id().map(str::to_owned)
        });
        tabs.push(tab);
    }
    press_found(&mut flow, Find::Id("footer-provider-usage".into()));
    assert!(details_open(&mut flow), "the chip opens its details");
    let first = tabs[0].clone();
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.select_tab(&first, window, cx)
    });
    flow.cx.run_until_parked();
    assert!(
        !details_open(&mut flow),
        "the details of the new chat left behind do not cover the next one's composer"
    );
}

fn sent_count(flow: &Flow, needle: &str) -> usize {
    flow.sent
        .frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter(|frame| frame.contains(needle))
        .count()
}

#[gpui::test]
fn the_refresh_chip_rereads_usage_and_the_details_account_opens_accounts(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.cx
        .update(|_, cx| crate::settings::runtime::init(flow.data.path(), cx));
    flow.open("session-rich");
    let read = "\"method\":\"usage.get\"";
    let before = sent_count(&flow, read);
    press_found(&mut flow, Find::Id("footer-provider-usage".into()));
    assert!(details_open(&mut flow), "the chip opens its details");
    press_found(&mut flow, Find::Id("refresh-footer-usage".into()));
    flow.until_sent(read, before + 1);
    assert!(details_open(&mut flow), "refreshing keeps the details open");
    press_found(&mut flow, Find::Id("footer-account".into()));
    assert!(
        !details_open(&mut flow),
        "the account button closes the details"
    );
    flow.until("Settings opens on Accounts", |workspace, cx| {
        let view = workspace.settings_view.as_ref()?;
        (view.read(cx).page() == "accounts").then_some(())
    });
    let located = flow.cx.update(minicode_ui::locator::fresh_frame);
    let back = located
        .iter()
        .find(|entry| entry.id.as_deref() == Some("back"))
        .expect("top-left Back button in Settings header")
        .clone();
    let forward = located
        .iter()
        .find(|entry| entry.id.as_deref() == Some("forward"))
        .expect("top-left Forward button in Settings header")
        .clone();
    assert_eq!(
        back.target,
        minicode_ui::locator::Target::Press,
        "opening Accounts from the composer popover enables top-left Back to close Settings"
    );
    assert_eq!(
        forward.target,
        minicode_ui::locator::Target::Surface,
        "unavailable Forward stays non-pressable"
    );
    flow.cx
        .simulate_click(forward.bounds.center(), Modifiers::none());
    flow.cx.run_until_parked();
    assert!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| workspace.settings_view.is_some()),
        "clicking disabled Forward leaves Settings open"
    );
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.rail_forward(window, cx)
    });
    flow.cx.run_until_parked();
    assert!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| workspace.settings_view.is_some()),
        "Forward shortcut stays inert when no forward visit exists"
    );
    flow.cx
        .simulate_click(back.bounds.center(), Modifiers::none());
    flow.cx.run_until_parked();
    flow.workspace.read_with(flow.cx, |workspace, _| {
        assert!(
            workspace.settings_view.is_none(),
            "clicking top-left Back closes Accounts Settings"
        );
        assert_eq!(
            workspace.decks.active_session(),
            Some("session-rich"),
            "closing Accounts Settings returns to the previous chat"
        );
    });
}
