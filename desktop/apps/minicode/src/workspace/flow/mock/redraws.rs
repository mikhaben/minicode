use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::Subscription;
use minicode_app_client::rules::session_list::RowIndicatorKind;
use minicode_connection::minicode_protocol::sessions::SessionsSend;
use minicode_connection::minicode_protocol::workspace::{FilesWriteText, WriteTextParams};

use super::journeys::{SAVED, demo_flow, restored};
use super::*;

type Counts = Rc<RefCell<BTreeMap<&'static str, usize>>>;

#[derive(Default)]
struct Notifies {
    counts: Counts,
    watching: Vec<Subscription>,
}

impl Notifies {
    fn of_workspace(flow: &mut Flow) -> Notifies {
        let mut notifies = Notifies::default();
        let (usage, overview, overlays, terminals) =
            flow.workspace.read_with(flow.cx, |workspace, _| {
                (
                    workspace.usage_footer.clone(),
                    workspace.overview.clone(),
                    workspace.overlays.clone(),
                    workspace.terminals.clone(),
                )
            });
        let workspace = flow.workspace.clone();
        notifies.watch(flow, "workspace", &workspace);
        notifies.watch(flow, "usage footer", &usage);
        notifies.watch(flow, "overview", &overview);
        notifies.watch(flow, "overlays", &overlays);
        notifies.watch(flow, "terminals", &terminals);
        notifies
    }

    fn watch<T: 'static>(&mut self, flow: &mut Flow, name: &'static str, entity: &Entity<T>) {
        self.counts.borrow_mut().insert(name, 0);
        let counts = self.counts.clone();
        let watching = flow.cx.update(|_, cx| {
            cx.observe(entity, move |_, _| {
                *counts.borrow_mut().entry(name).or_default() += 1;
            })
        });
        self.watching.push(watching);
    }

    fn taken(&self) -> BTreeMap<&'static str, usize> {
        std::mem::take(&mut *self.counts.borrow_mut())
    }
}

fn under_ceiling(counts: &BTreeMap<&'static str, usize>, ceilings: &[(&'static str, usize)]) {
    let over: Vec<String> = ceilings
        .iter()
        .filter(|(name, ceiling)| counts.get(name).copied().unwrap_or(0) > *ceiling)
        .map(|(name, ceiling)| format!("{name}: {} > {ceiling}", counts[name]))
        .collect();
    assert!(
        over.is_empty(),
        "more notifies than measured during the burst: {over:?}; all counts {counts:?}"
    );
}

fn turn_after(view: &Entity<SessionView>, cx: &App, sent: &str, titles: &[&str]) -> bool {
    view.read(cx).live().value().is_some_and(|value| {
        let blocks = &value.session.blocks;
        let Some(start) = blocks.iter().position(
            |block| matches!(block.as_ref(), Block::User(block) if block.text.contains(sent)),
        ) else {
            return false;
        };
        titles.iter().all(|title| {
            blocks[start..].iter().any(|block| match block.as_ref() {
                Block::Reasoning(block) => block.text.contains(title),
                Block::Tool(block) => block.title.contains(title),
                _ => false,
            })
        })
    })
}

fn row_waits_on_approval(workspace: &Workspace, id: &str) -> bool {
    workspace.rail_items.iter().any(|item| match &item.item {
        Item::Session(card) => card.id == id && card.needs_approval,
        _ => false,
    })
}

fn row_works(workspace: &Workspace, id: &str) -> bool {
    workspace.rail_items.iter().any(|item| match &item.item {
        Item::Session(card) => card.id == id && card.indicator.kind == RowIndicatorKind::Working,
        _ => false,
    })
}

fn send_on(flow: &mut Flow, env: Option<&str>, session_id: &str, text: &str) {
    let params = serde_json::from_value(serde_json::json!({
        "sessionId": session_id, "text": text
    }))
    .expect("send params");
    let request = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace
            .machine_of(env)
            .expect("the session's machine")
            .request::<SessionsSend>(params, cx)
    });
    flow.cx
        .spawn(async move |_| {
            let _receipt = request.await;
        })
        .detach();
}

#[gpui::test]
fn the_open_chat_streaming_notifies_no_more_views_than_measured(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let view = flow.view();
    let composer = view.read_with(flow.cx, |view, _| view.composer().clone());
    let mut notifies = Notifies::of_workspace(&mut flow);
    notifies.watch(&mut flow, "transcript", &view);
    notifies.watch(&mut flow, "composer", &composer);
    let sent = "Stream in view";
    send_on(&mut flow, None, SAVED, sent);
    let watched = view.clone();
    flow.until("the sent message reaches the open transcript", |_, cx| {
        turn_after(&watched, cx, sent, &[]).then_some(())
    });
    flow.until("the open turn reaches its approval", |workspace, cx| {
        (row_waits_on_approval(workspace, SAVED)
            && turn_after(
                &watched,
                cx,
                sent,
                &[
                    "Inspect the current project",
                    "Read src/main.ts",
                    "Update src/main.ts",
                ],
            ))
        .then_some(())
    });
    let counts = notifies.taken();
    assert!(counts["transcript"] > 0, "{counts:?}");
    under_ceiling(
        &counts,
        &[
            ("transcript", 6),
            ("workspace", 6),
            ("composer", 1),
            ("usage footer", 0),
            ("overview", 0),
            ("overlays", 0),
            ("terminals", 0),
        ],
    );
}

#[gpui::test]
fn an_unrelated_hidden_transcript_streaming_notifies_no_more_views_than_measured(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let root = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace.tree_root(cx).expect("the session's project")
    });
    let path = format!("{root}/notes.md");
    flow.call::<FilesWriteText>(WriteTextParams {
        path: path.clone(),
        content: "fixture\n".into(),
        expected: None,
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.tree_event(
            &minicode_files::tree::TreeEvent::Open { path, pin: true },
            window,
            cx,
        )
    });
    let pane = flow.until("the file opens", |workspace, cx| {
        let file = workspace.decks.active_file()?;
        let (pane, _) = workspace.editors.get(&file.id)?;
        pane.read(cx).editor()?;
        Some(pane.clone())
    });
    let mut notifies = Notifies::of_workspace(&mut flow);
    notifies.watch(&mut flow, "file", &pane);
    send_on(&mut flow, None, SAVED, "Stream in the background");
    flow.until("the hidden turn reaches its approval", |workspace, _| {
        row_waits_on_approval(workspace, SAVED).then_some(())
    });
    let counts = notifies.taken();
    under_ceiling(
        &counts,
        &[
            ("workspace", 6),
            ("file", 0),
            ("usage footer", 0),
            ("overview", 0),
            ("overlays", 0),
            ("terminals", 0),
        ],
    );
}

#[gpui::test]
fn a_remote_session_streaming_unopened_notifies_no_more_views_than_measured(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let remote_prefix = format!("remote://{MOCK_REMOTE}/");
    let remote = flow.until("an idle remote session is listed", |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| {
                row.cwd.starts_with(&remote_prefix)
                    && row.status == SessionStatus::Idle
                    && !row.needs_input
                    && !row.archived
            })
            .map(|row| row.id.clone())
    });
    flow.until("the remote row is drawn in the rail", |workspace, _| {
        shown(workspace, &remote).then_some(())
    });
    let view = flow.view();
    let composer = view.read_with(flow.cx, |view, _| view.composer().clone());
    let mut notifies = Notifies::of_workspace(&mut flow);
    notifies.watch(&mut flow, "open transcript", &view);
    notifies.watch(&mut flow, "composer", &composer);
    let (env, raw) = unscoped(&remote);
    send_on(&mut flow, env.as_deref(), &raw, "Keep running");
    flow.until("the remote row works", |workspace, _| {
        row_works(workspace, &remote).then_some(())
    });
    flow.until("the remote turn reaches its approval", |workspace, _| {
        row_waits_on_approval(workspace, &remote).then_some(())
    });
    let counts = notifies.taken();
    under_ceiling(
        &counts,
        &[
            ("workspace", 5),
            ("open transcript", 0),
            ("composer", 0),
            ("usage footer", 0),
            ("overview", 0),
            ("overlays", 0),
            ("terminals", 0),
        ],
    );
}

fn shown(workspace: &Workspace, id: &str) -> bool {
    workspace.rail_items.iter().any(|item| match &item.item {
        Item::Session(card) => card.id == id,
        _ => false,
    })
}
