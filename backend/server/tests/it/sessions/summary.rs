use minicode_client::{Client, Step, Subscription};
use minicode_harness::api::{Admission, HarnessEvent, HarnessSignal};
use minicode_kernel::CommandId;
use minicode_protocol::sessions::{
    ApprovalDecision, HostSessionSummary, QuestionReply, RequestId, SessionAnswerParams,
    SessionApproveParams, SessionAttention, SessionAttentionKind, SessionsAnswer, SessionsApprove,
    SessionsCreate, SessionsListParams, SessionsListTopic, SessionsSend, TurnState, UserQuestion,
};
use minicode_testkit::{ScriptStep, ScriptedHarness};
use serde_json::json;

use super::{Host, ask_approval, completed, fields, next, upserts_until, user};
use crate::client::SchemaCheck;

async fn subscribe(host: &Host, client: &Client) -> Subscription<SessionsListTopic> {
    let params = SessionsListParams {
        app: None,
        project_id: host.fixture.project.id.clone(),
        accept_unchanged: None,
        filter: None,
        known: None,
    };
    let mut list = client
        .subscribe::<SessionsListTopic>(params, None)
        .await
        .unwrap();
    let Some(Ok(Step::Snapshot { .. })) = list.next().await else {
        panic!("the list opens with a snapshot");
    };
    list
}

fn waits(kind: SessionAttentionKind, title: &str) -> Option<SessionAttention> {
    Some(SessionAttention {
        kind,
        title: title.to_owned(),
    })
}

#[tokio::test]
async fn attention_and_branch() {
    let question = ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::QuestionAsked {
        request_id: RequestId("q".to_owned()),
        title: Some("Pick a database".to_owned()),
        questions: vec![UserQuestion {
            id: "q1".to_owned(),
            header: Some("Database".to_owned()),
            prompt: "Which one?".to_owned(),
            multi_select: false,
            allow_custom: true,
            options: Vec::new(),
        }],
        call_id: None,
        auto_resolve_at: None,
    }));
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Submit(Admission::Accepted),
        ask_approval("7"),
        ScriptStep::Respond,
        question,
        ScriptStep::Respond,
        completed(),
    ]);
    let host = Host::with(harness).await;
    let check = SchemaCheck::default();
    let client = host.client("phone", &check).await;
    let params = serde_json::from_value(json!({ "projectId": host.fixture.project.id,
        "harness": "claude", "model": "claude:sonnet-5", "runtimeMode": "supervised" }))
    .unwrap();
    let session = client
        .command::<SessionsCreate>(CommandId("create".to_owned()), params)
        .await
        .unwrap()
        .session_id;
    let mut list = subscribe(&host, &client).await;
    let params = serde_json::from_value(json!({ "sessionId": session, "text": "Work" })).unwrap();
    client
        .command::<SessionsSend>(CommandId("send".to_owned()), params)
        .await
        .unwrap();
    let consistent = |rows: &[HostSessionSummary]| {
        for row in rows {
            assert_eq!(row.needs_input, row.attention.is_some(), "{row:#?}");
        }
    };

    let rows = upserts_until(&mut list, "the approval is listed", |row| {
        row.attention.is_some()
    })
    .await;
    consistent(&rows);
    let asked = rows.last().unwrap().clone();
    assert_eq!(
        asked.attention,
        waits(SessionAttentionKind::Approval, "Run a command?")
    );
    let approve = SessionApproveParams {
        app: None,
        session_id: session.clone(),
        run_id: asked.run_id.clone().unwrap(),
        request_id: RequestId("7".to_owned()),
        decision: ApprovalDecision::Allow,
    };
    client
        .command::<SessionsApprove>(CommandId("approve".to_owned()), approve)
        .await
        .unwrap();

    let rows = upserts_until(&mut list, "the question is listed", |row| {
        row.attention
            .as_ref()
            .is_some_and(|attention| attention.kind == SessionAttentionKind::Question)
    })
    .await;
    consistent(&rows);
    let asked = rows.last().unwrap().clone();
    assert_eq!(
        asked.attention,
        waits(SessionAttentionKind::Question, "Pick a database")
    );
    let answer = SessionAnswerParams {
        app: None,
        session_id: session.clone(),
        run_id: asked.run_id.clone().unwrap(),
        request_id: RequestId("q".to_owned()),
        reply: QuestionReply::Answered {
            answers: Default::default(),
            custom: [("q1".to_owned(), "SQLite".to_owned())].into(),
            files: Default::default(),
        },
    };
    client
        .command::<SessionsAnswer>(CommandId("answer".to_owned()), answer)
        .await
        .unwrap();
    let rows = upserts_until(&mut list, "the turn settles", |row| {
        row.latest_turn
            .as_ref()
            .is_some_and(|turn| turn.state == TurnState::Settled)
    })
    .await;
    consistent(&rows);
    assert_eq!(rows.last().unwrap().attention, None);
    assert_eq!(rows.last().unwrap().branch, None);

    let worktree = host.fixture.session("worktree", vec![user("u1", "Work")]);
    let worktree = next(&worktree, |value| {
        value.session.branch = Some("mc/feature".to_owned());
    });
    host.publish(&worktree, None, fields()).await;
    let rows = upserts_until(&mut list, "the worktree session is listed", |row| {
        row.id == "worktree"
    })
    .await;
    assert_eq!(rows.last().unwrap().branch.as_deref(), Some("mc/feature"));
    let renamed = next(&worktree, |value| {
        value.session.branch = Some("mc/renamed".to_owned());
    });
    host.publish(&renamed, Some(&worktree), fields()).await;
    let rows = upserts_until(&mut list, "the new branch is listed", |row| {
        row.id == "worktree" && row.revision == renamed.revision
    })
    .await;
    assert_eq!(rows.last().unwrap().branch.as_deref(), Some("mc/renamed"));
    check.assert_clean();
}

#[tokio::test]
async fn automation_id() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("phone", &check).await;
    let mut list = subscribe(&host, &client).await;

    let plain = host.fixture.session("plain", vec![user("u1", "Work")]);
    host.publish(&plain, None, fields()).await;
    let launched = host.fixture.session("launched", vec![user("u1", "Work")]);
    let launched = next(&launched, |value| {
        value.session.automation_id = Some("nightly".to_owned());
    });
    host.publish(&launched, None, fields()).await;

    let rows = upserts_until(&mut list, "both sessions are listed", |row| {
        row.id == "launched"
    })
    .await;
    let automation = |id: &str| {
        rows.iter()
            .rev()
            .find(|row| row.id == id)
            .unwrap_or_else(|| panic!("{id} is listed"))
            .automation_id
            .clone()
    };
    assert_eq!(automation("launched").as_deref(), Some("nightly"));
    assert_eq!(automation("plain"), None);
    check.assert_clean();
}
