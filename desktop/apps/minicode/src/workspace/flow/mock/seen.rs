use minicode_app_client::rules::session_list::RowIndicatorKind;

use super::journeys::demo_flow;
use super::*;

const MARK: &str = "\"method\":\"sessions.markSeen\"";

fn marks(flow: &Flow, session: &str) -> usize {
    let needle = format!("\"sessionId\":\"{session}\"");
    flow.sent
        .frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter(|frame| frame.contains(MARK) && frame.contains(&needle))
        .count()
}

fn until_marks(flow: &mut Flow, session: &str, times: usize) {
    let needle = format!("\"sessionId\":\"{session}\"");
    let sent = flow.sent.clone();
    flow.until(
        &format!("{times} sessions.markSeen frames for {session}"),
        |_, _| {
            (sent
                .frames
                .lock()
                .expect("sent frames")
                .iter()
                .filter(|frame| frame.contains(MARK) && frame.contains(&needle))
                .count()
                >= times)
                .then_some(())
        },
    );
}

fn indicator(workspace: &Workspace, session: &str) -> Option<RowIndicatorKind> {
    workspace
        .rail_items
        .iter()
        .find_map(|item| match &item.item {
            Item::Session(card) if card.id == session => Some(card.indicator.kind),
            _ => None,
        })
}

#[gpui::test]
fn the_focused_session_is_marked_seen_and_leaving_it_clears_done(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let done = flow.until(
        "the restored session is open and listed",
        |workspace, cx| {
            let open = workspace.open.as_ref()?.read(cx).row_id().to_owned();
            workspace.summary_of(&open).map(|_| open)
        },
    );
    assert_eq!(done, "session-rich", "the demo opens its unseen session");
    until_marks(&mut flow, &done, 1);
    flow.until(
        "the daemon records the open session as seen",
        |workspace, _| {
            let row = workspace.summary_of(&done)?;
            (row.seen_at.unwrap_or(0) >= row.updated_at).then_some(())
        },
    );
    assert_eq!(marks(&flow, &done), 1, "focus marks the session once");
    assert_ne!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| indicator(workspace, &done)),
        Some(RowIndicatorKind::Unseen),
        "the focused session never shows Done"
    );

    let other = flow.until("another idle session is listed", |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| row.id != done && row.status == SessionStatus::Idle && !row.archived)
            .map(|row| row.id.clone())
    });
    let other = other.as_str();
    flow.open(other);
    until_marks(&mut flow, &done, 2);
    until_marks(&mut flow, other, 1);
    flow.until("the session left no longer shows Done", |workspace, _| {
        let kind = indicator(workspace, &done)?;
        (kind != RowIndicatorKind::Unseen).then_some(())
    });
    assert_eq!(marks(&flow, &done), 2, "leaving marks it once more");

    flow.until_action(
        "the opened session offers Send",
        ComposerPrimaryAction::Send,
    );
    let before = marks(&flow, other);
    flow.send("Make the focused change");
    let approval = flow.approval();
    flow.allow(approval);
    flow.until("the focused turn settles", |workspace, cx| {
        let value = live_value(workspace, cx)?;
        let row = workspace.summary_of(other)?;
        (value.status == SessionStatus::Idle
            && row
                .latest_turn
                .as_ref()
                .is_some_and(|turn| turn.state == TurnState::Settled))
        .then_some(())
    });
    until_marks(&mut flow, other, before + 1);
    flow.until(
        "the turn finished while focused is recorded as seen",
        |workspace, _| {
            let row = workspace.summary_of(other)?;
            (row.seen_at.unwrap_or(0) >= row.updated_at).then_some(())
        },
    );
}
