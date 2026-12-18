use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use minicode_connection::minicode_protocol::sessions::{SessionStatus, TurnState};

use super::*;

pub const FLOW_WAIT: Duration = Duration::from_secs(20);

pub fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

pub fn field(line: &str, name: &str) -> String {
    line.split(' ')
        .find_map(|field| field.strip_prefix(name))
        .unwrap_or_else(|| panic!("no {name} in {line}"))
        .to_owned()
}

pub fn until<T>(
    cx: &mut TestAppContext,
    live: &Entity<Live>,
    what: &str,
    found: impl Fn(&Live) -> Option<T>,
) -> T {
    let started = Instant::now();
    let mut already_failed = HashMap::<String, Vec<(String, String)>>::new();
    loop {
        cx.run_until_parked();
        let failed = live.read_with(cx, |live, _| {
            let (session, failed) = failed_turns(live)?;
            let known = already_failed
                .entry(session)
                .or_insert_with(|| failed.clone());
            failed.into_iter().find(|turn| !known.contains(turn))
        });
        if let Some((run, error)) = failed {
            panic!("{what} cannot happen: home turn {run} failed: {error}");
        }
        if let Some(value) = live.read_with(cx, |live, _| found(live)) {
            return value;
        }
        if started.elapsed() > FLOW_WAIT {
            let state = live.read_with(cx, |live, _| {
                format!(
                    "status {:?}, sending {:?}, failure {:?}, home {:?}",
                    live.status,
                    live.sending,
                    live.failure,
                    live.home
                        .as_ref()
                        .map(|home| (home.status, &home.session.blocks))
                )
            });
            panic!("{what} did not happen within {FLOW_WAIT:?}; {state}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn failed_turns(live: &Live) -> Option<(String, Vec<(String, String)>)> {
    let home = live.home.as_ref()?;
    let failed = home
        .session
        .blocks
        .iter()
        .filter_map(|block| match block.as_ref() {
            Block::User(block) => block.turn.as_ref(),
            _ => None,
        })
        .filter(|turn| turn.state == TurnState::Failed)
        .map(|turn| (turn.run_id.clone(), turn.error.clone().unwrap_or_default()))
        .collect();
    Some((home.session.id.clone(), failed))
}

pub fn user_texts(live: &Live, text: &str) -> usize {
    live.home.as_ref().map_or(0, |home| {
        home.session
            .blocks
            .iter()
            .filter(|block| matches!(&***block, Block::User(user) if user.text == text))
            .count()
    })
}

pub fn answered(live: &Live, text: &str) -> Option<()> {
    let home = live
        .home
        .as_ref()
        .filter(|home| home.status == SessionStatus::Idle)?;
    home.session.blocks.iter().find_map(|block| match &**block {
        Block::Assistant(answer) if answer.text == text => Some(()),
        _ => None,
    })
}

pub fn running(live: &Live) -> bool {
    live.home
        .as_ref()
        .is_some_and(|home| home.status == SessionStatus::Running)
}

pub fn send(cx: &mut TestAppContext, live: &Entity<Live>, text: &str) {
    let sent = live.update(cx, |live, cx| live.send(text.into(), cx));
    assert!(sent.is_some(), "the live screen refused to send {text}");
}

pub fn uncertain(live: &Live) -> Option<String> {
    match &live.sending.as_ref()?.outcome {
        Outcome::Uncertain { command_id, .. } => Some(command_id.clone()),
        _ => None,
    }
}

pub fn open(live: &Live) -> Option<()> {
    (matches!(live.status, Status::Open { .. }) && live.home.is_some()).then_some(())
}

pub fn waiting_approval(live: &Live) -> Option<String> {
    match live.open_request()? {
        TurnRequest::Approval(approval) => Some(approval.request_id.0),
        TurnRequest::Question { .. } => None,
    }
}

pub fn approve_and_finish(cx: &mut TestAppContext, live: &Entity<Live>, answer: &str) {
    let request = until(cx, live, "a pending approval", waiting_approval);
    live.update(cx, |live, cx| {
        live.approve(&request, ApprovalDecision::Allow, cx)
    });
    until(cx, live, "the approved turn's answer", |live| {
        answered(live, answer)
    });
}

pub fn stop_running_turn(cx: &mut TestAppContext, live: &Entity<Live>) {
    until(cx, live, "a running turn", |live| {
        running(live).then_some(())
    });
    live.update(cx, |live, cx| live.stop(cx));
    until(cx, live, "the stopped turn", |live| {
        (!running(live)).then_some(())
    });
}
