use minicode_protocol::ForgeId;
use minicode_protocol::inbox::InboxCommit;

use super::*;

const T0: &str = "2026-11-05T10:00:00Z";
const T0_MS: i64 = 1_793_872_800_000;

fn item(updated_at: &str, state: &str) -> InboxItem {
    InboxItem {
        provider: ForgeId::new("github"),
        kind: InboxKind::Pr,
        number: 7,
        title: "Sidebar polish".into(),
        url: "https://github.com/acme/atlas/pull/7".into(),
        state: state.into(),
        updated_at: updated_at.into(),
        labels: Vec::new(),
        assignees: Vec::new(),
        draft: false,
        repo: "Acme/Atlas".into(),
        project_path: "/repo".into(),
        state_reason: None,
        created_at: None,
        attention_reason: None,
        unread: None,
        notification_id: None,
        author: None,
        author_bot: None,
    }
}

fn row(id: &str, updated_at: i64, archived: bool) -> LinkedRow {
    LinkedRow {
        id: id.into(),
        linked: LinkedWorkItem {
            kind: WorkItemKind::Pr,
            repo: "acme/atlas".into(),
            number: 7,
            url: "https://github.com/acme/atlas/pull/7".into(),
        },
        archived,
        updated_at,
    }
}

fn comment(id: &str, kind: &str, at: &str, body: &str, replies: Vec<InboxComment>) -> InboxComment {
    InboxComment {
        id: id.into(),
        kind: kind.into(),
        author: "ada".into(),
        author_avatar_url: String::new(),
        body: body.into(),
        created_at: at.into(),
        url: format!("https://github.com/acme/atlas/pull/7#{id}"),
        state: if kind == "review" {
            "APPROVED".into()
        } else {
            String::new()
        },
        path: String::new(),
        line: None,
        resolved: false,
        thread_id: String::new(),
        replies,
    }
}

#[test]
fn a_session_shows_an_update_when_its_item_changed_after_its_last_turn_and_read() {
    assert_eq!(parse_time_ms(T0), Some(T0_MS));
    let changed = item(T0, "open");
    let items = [&changed];
    let rows = [
        row("old", T0_MS - 1, false),
        row("newer", T0_MS, false),
        row("archived", T0_MS - 1, true),
        row("read", T0_MS - 5, false),
    ];
    let updates = linked_updates(&rows, &items, |id| if id == "read" { T0_MS } else { 0 });
    assert_eq!(updates.keys().collect::<Vec<_>>(), ["old"]);
    assert_eq!(updates["old"].since, T0_MS - 1);
    assert_eq!(updates["old"].updated_at, T0_MS);
}

#[test]
fn seen_marks_keep_the_newest_and_trim_to_500() {
    let mut seen = BTreeMap::new();
    mark_seen(&mut seen, "a", 5);
    mark_seen(&mut seen, "a", 3);
    assert_eq!(seen["a"], 5);
    for at in 0..SEEN_LIMIT as i64 {
        mark_seen(&mut seen, &format!("s{at}"), 10 + at);
    }
    assert_eq!(seen.len(), SEEN_LIMIT);
    assert!(!seen.contains_key("a"));
}

#[test]
fn a_ready_card_lists_new_activity_newest_first_with_counts() {
    let update = LinkedUpdate {
        session_id: "s".into(),
        item: item(T0, "OPEN"),
        since: T0_MS - 60_000,
        updated_at: T0_MS,
    };
    let thread = InboxThread {
        comments: vec![
            comment(
                "old",
                "comment",
                "2026-11-05T09:00:00Z",
                "before",
                Vec::new(),
            ),
            comment(
                "c1",
                "comment",
                "2026-11-05T09:59:30Z",
                "Looks   good\nthanks",
                vec![comment(
                    "r1",
                    "review_comment",
                    "2026-11-05T09:59:50Z",
                    "nit",
                    Vec::new(),
                )],
            ),
            comment(
                "v1",
                "review",
                "2026-11-05T09:59:40Z",
                "Ship it",
                Vec::new(),
            ),
        ],
        truncated: false,
        review_decision: String::new(),
        base_ref_name: String::new(),
        head_ref_name: String::new(),
        commits: vec![InboxCommit {
            oid: "abcdef1234".into(),
            message_headline: "Fix focus".into(),
            author: "bob".into(),
            committed_date: "2026-11-05T09:59:55Z".into(),
            url: "https://github.com/acme/atlas/commit/abcdef1234".into(),
        }],
    };
    let card = complete_card(&pending_card(&update), &thread);
    assert_eq!(card.status, CardStatus::Ready);
    assert_eq!(
        card.entries
            .iter()
            .map(|entry| (entry_label(entry), entry.text.as_str()))
            .collect::<Vec<_>>(),
        [
            ("Commit abcdef1".to_owned(), "Fix focus"),
            ("Review comment".to_owned(), "nit"),
            ("Review".to_owned(), "Approved: Ship it"),
            ("Comment".to_owned(), "Looks good thanks"),
        ]
    );
    assert_eq!(
        card.counts,
        ActivityCounts {
            comments: 2,
            reviews: 1,
            commits: 1
        }
    );
    assert_eq!(
        update_summary(&card),
        "1 new commit · 1 new review · 2 new comments"
    );
    assert_eq!(agent_label(&card), "Review with agent");
    assert_eq!(open_label(&card), "Open commit");
    assert!(!is_discussion(&card));
    assert_eq!(terminal_state(&card), None);
    let prompt = activity_prompt(&card);
    assert!(prompt.starts_with("Review the new commit and continue the work where needed.\n\nThe linked GitHub pull request has new activity:\n\n#7 Sidebar polish\nhttps://github.com/acme/atlas/pull/7\n\n- commit by @bob: Fix focus\n- review comment by @ada: nit"));
}

#[test]
fn an_empty_card_reads_its_status_and_a_closed_item_offers_cleanup() {
    let update = LinkedUpdate {
        session_id: "s".into(),
        item: item(T0, "MERGED"),
        since: 0,
        updated_at: T0_MS,
    };
    let pending = pending_card(&update);
    assert_eq!(update_summary(&pending), "Loading change details…");
    assert_eq!(terminal_state(&pending), Some(TerminalState::PrMerged));
    let error = UpdateCard {
        status: CardStatus::Error,
        ..pending.clone()
    };
    assert_eq!(
        update_summary(&error),
        "Updated on GitHub · details unavailable"
    );
    let ready = UpdateCard {
        status: CardStatus::Ready,
        kind: WorkItemKind::Issue,
        state: "closed".into(),
        ..pending
    };
    assert_eq!(update_summary(&ready), "Metadata or status changed");
    assert_eq!(terminal_state(&ready), Some(TerminalState::IssueClosed));
    assert_eq!(agent_label(&ready), "Continue with agent");
    assert_eq!(open_label(&ready), "Open issue");
    assert!(
        activity_prompt(&ready).ends_with("- Metadata or status changed; current state: closed")
    );
}

#[test]
fn long_text_clips_to_140_units_with_an_ellipsis() {
    let clipped = concise(&"a".repeat(200));
    assert_eq!(clipped.chars().count(), 140);
    assert!(clipped.ends_with('…'));
    assert_eq!(concise(&"a".repeat(140)).chars().count(), 140);
}

#[test]
fn the_apps_own_change_is_consumed_once_and_expires_after_ten_minutes() {
    let mine = item(T0, "open");
    let other = InboxItem {
        number: 8,
        ..mine.clone()
    };
    let mut pending = vec![SelfActivity::of(&mine, T0_MS)];
    assert!(!consume_self_activity(&mut pending, &other, T0_MS));
    assert!(consume_self_activity(&mut pending, &mine, T0_MS));
    assert!(!consume_self_activity(&mut pending, &mine, T0_MS));
    let mut stale = vec![SelfActivity::of(&mine, T0_MS)];
    assert!(!consume_self_activity(
        &mut stale,
        &mine,
        T0_MS + SELF_ACTIVITY_MS + 1
    ));
    let unscoped = SelfActivity {
        repo: None,
        number: None,
        project_path: None,
        ..SelfActivity::of(&mine, T0_MS)
    };
    assert!(!unscoped.matches(&mine));
}

#[test]
fn a_push_from_the_changes_panel_matches_its_pr_in_that_project_only() {
    let mine = item(T0, "open");
    let pushed = SelfActivity::pr(7, "/repo/", T0_MS);
    assert!(pushed.matches(&mine));
    assert!(!pushed.matches(&InboxItem {
        number: 8,
        ..mine.clone()
    }));
    assert!(!pushed.matches(&InboxItem {
        project_path: "/elsewhere".into(),
        ..mine.clone()
    }));
    assert!(!pushed.matches(&InboxItem {
        kind: InboxKind::Issue,
        ..mine
    }));
}

#[test]
fn a_created_pr_url_names_its_number() {
    for (url, number) in [
        ("https://github.com/acme/atlas/pull/42", Some(42)),
        ("https://github.com/acme/atlas/pull/42/files\n", Some(42)),
        ("https://github.com/acme/atlas/pull/42?draft=1", Some(42)),
        ("https://github.com/acme/atlas/pull/42#top", Some(42)),
        ("https://github.com/acme/atlas/pull/0", None),
        ("https://github.com/acme/atlas/pull/x42", None),
        ("https://github.com/acme/atlas/issues/42", None),
    ] {
        assert_eq!(created_pr_number(url), number, "{url}");
    }
}
