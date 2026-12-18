use super::*;

const WATCHED: &str = "inbox.poll.watch";

fn on_event(id: &str, cwd: &str, event: &str) -> Value {
    let mut definition = on_issues(id, cwd);
    definition["triggers"] = json!([{ "id": "work", "kind": "github", "event": event }]);
    definition
}

const MEMBERS: &str = "SELECT item_key FROM inbox_watch_members";
const PRIMED: &str = "SELECT scope FROM inbox_watermarks WHERE scope LIKE 'watch:%'";

#[tokio::test(flavor = "multi_thread")]
async fn a_review_request_fires_once_and_what_already_waited_fires_nothing() {
    let waiting = vec![(1, OLD.to_owned())];
    let answers = Answers {
        reviews: waiting.clone(),
        ..Answers::default()
    };
    let rig = Rig::start(&["automations/any-turn.jsonl"], &answers, &[]).await;
    let project = rig.flow.open_project(&rig.client).await;
    upsert(
        &rig.client,
        on_event("review", &project.cwd, "review_requested"),
    )
    .await;
    rig.logged_rounds(WATCHED, 3, Some("review")).await;
    assert_eq!(rig.rows(PRIMED).len(), 1);

    let mut more = answers.clone();
    more.reviews.push((2, OLD.to_owned()));
    rig.answer(&more);
    let fired = rig.until("review", |runs| runs.len() == 1).await;
    assert_eq!(issue_number(&fired[0]), 2, "{fired:?}");
    let key = fired[0].event_key.as_deref().unwrap();
    assert!(key.starts_with("review_requested:"), "{key}");
    assert!(key.ends_with(":github:pr:acme/app:2"), "{key}");
    assert_eq!(fired[0].event.as_deref(), Some("review_requested"));
    assert_eq!(
        fired[0].linked_work_item.as_ref().map(|item| item.number),
        Some(2),
        "a watch run relies on its stored link"
    );
    rig.until("review", |runs| {
        count(runs, AutomationRunStatus::Succeeded) == 1
    })
    .await;
    let texts = user_texts(&rig.flow.fake.log());
    assert!(
        texts.iter().any(|text| text.contains("Pull request 2")),
        "{texts:?}"
    );
    rig.logged_rounds(WATCHED, 3, None).await;
    assert_eq!(runs(&rig.client, "review").await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_assignment_fires_for_a_pull_request_and_for_an_issue() {
    let rig = Rig::start(&["automations/any-turn.jsonl"; 2], &Answers::default(), &[]).await;
    let project = rig.flow.open_project(&rig.client).await;
    upsert(
        &rig.client,
        on_event("mine", &project.cwd, "assigned_to_me"),
    )
    .await;
    rig.logged_rounds(WATCHED, 3, Some("mine")).await;
    rig.answer(&Answers {
        assigned_prs: vec![(4, OLD.to_owned())],
        assigned_open: vec![(4, OLD.to_owned())],
        ..Answers::default()
    });
    let fired = rig.until("mine", |runs| runs.len() == 2).await;
    let mut keys: Vec<&str> = fired
        .iter()
        .map(|run| run.event_key.as_deref().unwrap())
        .collect();
    keys.sort_unstable_by_key(|key| key.ends_with("pr:acme/app:4"));
    assert!(keys[0].ends_with(":github:issue:acme/app:4"), "{keys:?}");
    assert!(keys[1].ends_with(":github:pr:acme/app:4"), "{keys:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_fires_what_arrived_meanwhile_and_repeats_nothing() {
    let answers = Answers {
        reviews: vec![(1, OLD.to_owned())],
        ..Answers::default()
    };
    let mut rig = Rig::start(&["automations/any-turn.jsonl"; 2], &answers, &[]).await;
    let project = rig.flow.open_project(&rig.client).await;
    upsert(
        &rig.client,
        on_event("review", &project.cwd, "review_requested"),
    )
    .await;
    rig.logged_rounds(WATCHED, 3, Some("review")).await;
    let mut more = answers.clone();
    more.reviews.push((2, OLD.to_owned()));
    rig.answer(&more);
    rig.until("review", |runs| {
        count(runs, AutomationRunStatus::Succeeded) == 1
    })
    .await;

    rig.flow.daemon.stop();
    more.reviews.push((3, OLD.to_owned()));
    rig.answer(&more);
    rig.flow.daemon.restart();
    rig.client = rig.flow.daemon.connect_desktop(None).await;
    let fired = rig
        .until("review", |runs| {
            count(runs, AutomationRunStatus::Succeeded) == 2
        })
        .await;
    let mut numbers: Vec<u64> = fired.iter().map(issue_number).collect();
    numbers.sort_unstable();
    assert_eq!(numbers, [2, 3]);
    rig.logged_rounds(WATCHED, 3, None).await;
    assert_eq!(runs(&rig.client, "review").await.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_gone_long_enough_fires_again_when_it_returns() {
    let answers = Answers {
        reviews: vec![(1, OLD.to_owned())],
        ..Answers::default()
    };
    let mut rig = Rig::start(&["automations/any-turn.jsonl"; 2], &Answers::default(), &[]).await;
    let project = rig.flow.open_project(&rig.client).await;
    upsert(
        &rig.client,
        on_event("review", &project.cwd, "review_requested"),
    )
    .await;
    rig.logged_rounds(WATCHED, 3, Some("review")).await;
    rig.answer(&answers);
    rig.until("review", |runs| {
        count(runs, AutomationRunStatus::Succeeded) == 1
    })
    .await;
    assert_eq!(rig.rows(MEMBERS).len(), 1);

    rig.answer(&Answers::default());
    rig.flow.daemon.stop();
    {
        let db = rusqlite::Connection::open(rig.flow.daemon.data("db/host.db")).unwrap();
        let aged = db
            .execute("UPDATE inbox_watch_members SET missing_since = 1", [])
            .unwrap();
        assert_eq!(aged, 1);
    }
    rig.flow.daemon.restart();
    rig.client = rig.flow.daemon.connect_desktop(None).await;
    rig.until_rows(MEMBERS, 0).await;
    assert_eq!(runs(&rig.client, "review").await.len(), 1);

    rig.answer(&answers);
    let fired = rig.until("review", |runs| runs.len() == 2).await;
    assert_ne!(fired[0].event_key, fired[1].event_key);
    assert_eq!(issue_number(&fired[0]), issue_number(&fired[1]));
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_wanted_list_is_searched_and_turning_it_off_forgets_it() {
    let answers = Answers {
        reviews: vec![(1, OLD.to_owned())],
        ..Answers::default()
    };
    let rig = Rig::start(&[], &answers, &[]).await;
    let project = rig.flow.open_project(&rig.client).await;
    let mut definition = on_issues("triage", &project.cwd);
    upsert(&rig.client, definition.clone()).await;
    rig.set_scope(scope_value(&[project.cwd.as_str()], false, false))
        .await;
    rig.rounds(3, Some("triage")).await;
    let searched = rig.searches();
    assert!(
        searched.iter().all(|q| !q.contains("@me")),
        "an opened trigger needs no watch list: {searched:?}"
    );

    definition = on_event("triage", &project.cwd, "review_requested");
    upsert(&rig.client, definition.clone()).await;
    rig.logged_rounds(WATCHED, 3, Some("triage")).await;
    let searched = rig.searches();
    assert!(searched.iter().any(|q| q == REVIEW_SEARCH), "{searched:?}");
    assert!(
        !searched.iter().any(|q| q.contains("assignee:@me")),
        "{searched:?}"
    );
    assert_eq!(rig.rows(MEMBERS).len(), 1);
    assert_eq!(rig.rows(PRIMED).len(), 1);

    definition["enabled"] = json!(false);
    upsert(&rig.client, definition.clone()).await;
    rig.until_rows(MEMBERS, 0).await;
    rig.until_rows(PRIMED, 0).await;
    let settled = rig.searches().len();
    rig.display_rounds(3).await;
    let after: Vec<String> = rig.searches().split_off(settled);
    assert!(
        !after.iter().any(|q| q == REVIEW_SEARCH),
        "the list kept running: {after:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_watch_list_reads_every_page_and_a_failed_one_changes_nothing() {
    let first: Vec<(u64, String)> = (1..=100).map(|number| (number, OLD.to_owned())).collect();
    let answers = Answers {
        reviews: first.clone(),
        reviews_next: vec![(101, OLD.to_owned())],
        ..Answers::default()
    };
    let rig = Rig::start(&["automations/any-turn.jsonl"], &answers, &[]).await;
    let project = rig.flow.open_project(&rig.client).await;
    upsert(
        &rig.client,
        on_event("review", &project.cwd, "review_requested"),
    )
    .await;
    rig.logged_rounds(WATCHED, 3, Some("review")).await;
    assert_eq!(rig.rows(MEMBERS).len(), 101);

    rig.answer(&Answers {
        reviews_fail: true,
        ..answers.clone()
    });
    rig.logged_rounds(WATCHED, 3, Some("review")).await;
    let missing = "SELECT item_key FROM inbox_watch_members WHERE missing_since IS NOT NULL";
    assert_eq!(rig.rows(missing).len(), 0);

    let mut more = answers;
    more.reviews_next.push((102, OLD.to_owned()));
    rig.answer(&more);
    let fired = rig.until("review", |runs| runs.len() == 1).await;
    assert_eq!(issue_number(&fired[0]), 102, "{fired:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn toggling_assigned_to_me_starts_nothing_older_than_the_toggle() {
    let existing = vec![(3, now_text())];
    let answers = Answers {
        everything: existing.clone(),
        ..Answers::default()
    };
    let rig = Rig::start(&[], &answers, &[]).await;
    let project = rig.flow.open_project(&rig.client).await;
    upsert(&rig.client, on_issues("triage", &project.cwd)).await;
    let cwd = project.cwd.as_str();
    rig.set_scope(scope_value(&[cwd], true, false)).await;
    rig.rounds(3, Some("triage")).await;
    rig.set_scope(scope_value(&[cwd], false, true)).await;
    rig.rounds(3, Some("triage")).await;
    rig.answer(&Answers {
        assigned: existing,
        everything: answers.everything.clone(),
        ..Answers::default()
    });
    rig.set_scope(scope_value(&[cwd], true, false)).await;
    rig.rounds(3, Some("triage")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unassigned_issue_fires_with_assigned_to_me_on() {
    let rig = Rig::start(&["automations/any-turn.jsonl"], &Answers::default(), &[]).await;
    let project = rig.flow.open_project(&rig.client).await;
    upsert(&rig.client, on_issues("triage", &project.cwd)).await;
    rig.set_scope(scope_value(&[project.cwd.as_str()], true, false))
        .await;
    rig.rounds(3, Some("triage")).await;
    rig.answer(&Answers {
        everything: numbered(1..=1),
        ..Answers::default()
    });
    let fired = rig.until("triage", |runs| runs.len() == 1).await;
    assert_eq!(issue_number(&fired[0]), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_project_fires_only_its_new_items() {
    let answers = Answers {
        everything: vec![(1, OLD.to_owned()), (2, now_text())],
        ..Answers::default()
    };
    let rig = Rig::start(&["automations/any-turn.jsonl"], &answers, &[]).await;
    let project = rig.flow.open_project(&rig.client).await;
    upsert(&rig.client, on_issues("triage", &project.cwd)).await;
    rig.rounds(3, Some("triage")).await;
    let mut more = answers.clone();
    more.everything.push((3, now_text()));
    rig.answer(&more);
    let fired = rig
        .until("triage", |runs| {
            count(runs, AutomationRunStatus::Succeeded) == 1
        })
        .await;
    assert_eq!(issue_number(&fired[0]), 3, "{fired:?}");
    rig.rounds(3, None).await;
    assert_eq!(runs(&rig.client, "triage").await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_trigger_turned_back_on_starts_nothing_from_its_time_off() {
    let rig = Rig::start(&[], &Answers::default(), &[]).await;
    let project = rig.flow.open_project(&rig.client).await;
    let mut definition = on_issues("triage", &project.cwd);
    upsert(&rig.client, definition.clone()).await;
    rig.set_scope(scope_value(&[project.cwd.as_str()], false, false))
        .await;
    rig.rounds(3, Some("triage")).await;
    definition["enabled"] = json!(false);
    upsert(&rig.client, definition.clone()).await;
    rig.display_rounds(3).await;
    rig.answer(&Answers {
        everything: numbered(1..=2),
        ..Answers::default()
    });
    rig.display_rounds(3).await;
    definition["enabled"] = json!(true);
    upsert(&rig.client, definition).await;
    rig.rounds(3, Some("triage")).await;
}
