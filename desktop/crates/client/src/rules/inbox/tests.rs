use minicode_protocol::ForgeId;
use minicode_protocol::inbox::InboxLabel;

use super::*;

fn item(number: u64, updated_at: &str) -> InboxItem {
    InboxItem {
        provider: ForgeId::new("github"),
        kind: InboxKind::Issue,
        number,
        title: "Item".into(),
        url: "https://github.com/acme/web/issues/1".into(),
        state: "open".into(),
        updated_at: updated_at.into(),
        labels: Vec::new(),
        assignees: Vec::new(),
        draft: false,
        repo: "acme/web".into(),
        project_path: "/tmp/web".into(),
        state_reason: None,
        created_at: None,
        attention_reason: None,
        unread: None,
        notification_id: None,
        author: None,
        author_bot: None,
    }
}

fn numbers(items: Vec<&InboxItem>) -> Vec<u64> {
    items.into_iter().map(|item| item.number).collect()
}

const NOW: &str = "2026-08-27T15:00:00Z";

fn now() -> i64 {
    parse_time_ms(NOW).expect("a fixed time")
}

#[test]
fn filters_hide_projects_kinds_and_statuses_and_search_the_rest() {
    let mut docs = item(2, "2026-08-27T10:00:00Z");
    docs.project_path = "/tmp/docs/".into();
    let mut loose = item(3, "2026-08-27T10:00:00Z");
    loose.project_path = String::new();
    let mut pr = item(4, "2026-08-27T10:00:00Z");
    pr.kind = InboxKind::Pr;
    pr.title = "Fix checkout".into();
    let mut merged = item(5, "2026-08-27T10:00:00Z");
    merged.state = "merged".into();
    let mut draft = item(6, "2026-08-27T10:00:00Z");
    draft.draft = true;
    let rows = vec![
        item(1, "2026-08-27T10:00:00Z"),
        docs,
        loose,
        pr,
        merged,
        draft,
    ];
    let tz = TimeZone::UTC;
    let mut filters = default_filters();
    assert_eq!(
        numbers(apply_filters(&rows, &filters, "", now(), &tz, None)),
        [1, 2, 3, 4, 5, 6]
    );
    filters.hidden_projects = vec!["/tmp/docs".into()];
    assert_eq!(
        numbers(apply_filters(&rows, &filters, "", now(), &tz, None)),
        [1, 3, 4, 5, 6]
    );
    filters.hidden_kinds = vec![WorkItemKind::Issue];
    assert_eq!(
        numbers(apply_filters(&rows, &filters, "", now(), &tz, None)),
        [4]
    );
    filters.hidden_kinds.clear();
    filters.status.merged = true;
    filters.status.draft = true;
    assert_eq!(
        numbers(apply_filters(&rows, &filters, "", now(), &tz, None)),
        [5, 6]
    );
    filters.status = default_filters().status;
    assert_eq!(
        numbers(apply_filters(&rows, &filters, "checkout", now(), &tz, None)),
        [4]
    );
    assert_eq!(
        numbers(apply_filters(
            &rows,
            &filters,
            "pull request",
            now(),
            &tz,
            None
        )),
        [4]
    );
    assert_eq!(
        numbers(apply_filters(&rows, &filters, "#6", now(), &tz, None)),
        [6]
    );
}

#[test]
fn the_time_filter_keeps_items_updated_since_its_start() {
    let rows = vec![
        item(1, "2026-08-27T10:00:00Z"),
        item(2, "2026-08-20T10:00:00Z"),
        item(3, "nonsense"),
    ];
    let mut filters = default_filters();
    filters.time = InboxTime::Today;
    let tz = TimeZone::UTC;
    assert_eq!(
        numbers(apply_filters(&rows, &filters, "", now(), &tz, None)),
        [1]
    );
    filters.time = InboxTime::Month;
    assert_eq!(
        numbers(apply_filters(&rows, &filters, "", now(), &tz, None)),
        [1, 2]
    );
}

#[test]
fn a_source_tab_scopes_items_and_gitlab_attention_ignores_hidden_projects() {
    let mut gitlab = item(9, "2026-08-27T10:00:00Z");
    gitlab.provider = ForgeId::new("gitlab");
    let rows = vec![item(1, "2026-08-27T10:00:00Z"), gitlab];
    let mut filters = default_filters();
    let tz = TimeZone::UTC;
    assert_eq!(
        numbers(apply_filters(
            &rows,
            &filters,
            "",
            now(),
            &tz,
            Some(InboxSource::Gitlab)
        )),
        [9]
    );
    filters.hidden_projects = vec!["/tmp/web".into()];
    assert!(apply_filters(&rows, &filters, "", now(), &tz, Some(InboxSource::Gitlab)).is_empty());
    filters.assigned_to_me = true;
    assert_eq!(
        numbers(apply_filters(
            &rows,
            &filters,
            "",
            now(),
            &tz,
            Some(InboxSource::Gitlab)
        )),
        [9]
    );
    assert!(apply_filters(&rows, &filters, "", now(), &tz, Some(InboxSource::Github)).is_empty());
}

#[test]
fn the_fetch_widens_unless_only_open_or_draft_is_checked() {
    let mut filters = default_filters();
    assert!(!has_active_filters(&filters));
    assert_eq!(fetch_state(&filters), StateFilter::All);
    filters.status.draft = true;
    assert!(has_active_filters(&filters));
    assert_eq!(fetch_state(&filters), StateFilter::Open);
    filters.status.merged = true;
    assert_eq!(fetch_state(&filters), StateFilter::All);
    let mut hidden = default_filters();
    hidden.hidden_projects = vec!["/tmp/gone".into(), "/tmp/web/".into()];
    assert_eq!(
        prune_filters(&hidden, ["/tmp/web"]).hidden_projects,
        ["/tmp/web/"]
    );
}

#[test]
fn sources_show_until_known_disconnected_and_fall_back_to_the_first_visible() {
    let unknown = SourceConnections::default();
    assert_eq!(visible_sources(unknown), InboxSource::ALL);
    assert!(connectable_sources(unknown).is_empty());
    let gitlab_only = SourceConnections {
        github: Some(false),
        gitlab: Some(true),
    };
    assert_eq!(visible_sources(gitlab_only), [InboxSource::Gitlab]);
    assert_eq!(connectable_sources(gitlab_only), [InboxSource::Github]);
    assert_eq!(
        resolve_source(InboxSource::Github, gitlab_only),
        InboxSource::Gitlab
    );
    assert_eq!(
        resolve_source(InboxSource::Gitlab, gitlab_only),
        InboxSource::Gitlab
    );
    let none = SourceConnections {
        github: Some(false),
        gitlab: Some(false),
    };
    assert_eq!(
        resolve_source(InboxSource::Gitlab, none),
        InboxSource::Github
    );
}

#[test]
fn keys_tell_providers_and_repositories_apart_and_pages_merge_newest_first() {
    let mut other = item(1, "2026-08-27T09:00:00Z");
    other.repo = "Acme/API".into();
    let mut gitlab = item(1, "2026-08-27T11:00:00Z");
    gitlab.provider = ForgeId::new("gitlab");
    assert_eq!(item_key(&item(1, "")), "github:acme/web:issue:1");
    assert_eq!(item_key(&other), "github:acme/api:issue:1");
    assert_eq!(item_key(&gitlab), "gitlab:acme/web:issue:1");
    let mut stale = item(1, "2026-08-20T00:00:00Z");
    stale.title = "stale".into();
    let first = vec![item(1, "2026-08-27T10:00:00Z"), other];
    let merged = merge_pages(&first, &[stale, gitlab]);
    assert_eq!(
        merged.iter().map(item_key).collect::<Vec<_>>(),
        [
            "gitlab:acme/web:issue:1",
            "github:acme/web:issue:1",
            "github:acme/api:issue:1"
        ]
    );
    assert_eq!(merged[1].title, "Item");
}

#[test]
fn rail_projects_drop_remote_and_duplicate_paths_with_the_current_first() {
    let paths = [
        "/a".to_owned(),
        "/b/".to_owned(),
        "/b".to_owned(),
        "remote://x/c".to_owned(),
    ];
    assert_eq!(projects_for_rail(&paths, "/b"), ["/b/", "/a"]);
    assert_eq!(projects_for_rail(&paths, ""), ["/a", "/b/"]);
    assert_eq!(
        list_cache_key(&paths, true, StateFilter::Open),
        "1:open:/a|/b"
    );
}

#[test]
fn status_marks_read_from_the_glyph_and_completed_issues_close_as_done() {
    let mut issue = item(1, "");
    assert_eq!(
        status_mark(&issue),
        (StatusGlyph::OpenIssue, StatusTone::Done, ItemStatus::Open)
    );
    issue.state = "closed".into();
    assert_eq!(status_mark(&issue).0, StatusGlyph::ClosedIssue);
    issue.state_reason = Some(" Completed ".into());
    assert_eq!(
        status_mark(&issue),
        (
            StatusGlyph::Completed,
            StatusTone::Command,
            ItemStatus::Closed
        )
    );
    let mut pr = item(2, "");
    pr.kind = InboxKind::Pr;
    pr.state = "closed".into();
    assert_eq!(status_mark(&pr).0, StatusGlyph::ClosedPr);
    pr.draft = true;
    assert_eq!(
        status_mark(&pr),
        (StatusGlyph::Draft, StatusTone::Tertiary, ItemStatus::Draft)
    );
    pr.provider = ForgeId::new("gitlab");
    assert_eq!(kind_label(&pr), "Merge request");
}

#[test]
fn labels_word_reviews_attention_and_label_colors() {
    assert_eq!(
        review_decision_label("changes_requested"),
        "Changes requested"
    );
    assert_eq!(review_decision_label("other"), "");
    assert_eq!(review_state_label("COMMENTED"), "Commented");
    assert_eq!(
        gitlab_attention_label("directly_addressed"),
        "Mentioned you"
    );
    assert_eq!(gitlab_attention_label("new_thing_here"), "New thing here");
    assert_eq!(
        label_color(" 8b5cf6 ").map(|color| color.packed()),
        Some(0x8b5cf6)
    );
    assert!(label_color("8b5cf").is_none());
    let label = InboxLabel {
        name: "desktop".into(),
        color: "zzzzzz".into(),
    };
    assert!(label_color(&label.color).is_none());
}

#[test]
fn relative_time_reads_as_intl_with_numeric_auto() {
    let now = parse_time_ms("2026-08-27T12:00:00Z").expect("a fixed time");
    assert_eq!(
        format_relative_time("2026-08-27T10:00:00Z", now),
        "2 hours ago"
    );
    assert_eq!(
        format_relative_time("2026-08-27T11:59:50Z", now),
        "10 seconds ago"
    );
    assert_eq!(format_relative_time("2026-08-27T12:00:00Z", now), "now");
    assert_eq!(
        format_relative_time("2026-08-26T12:00:00Z", now),
        "yesterday"
    );
    assert_eq!(
        format_relative_time("2026-08-20T12:00:00Z", now),
        "last week"
    );
    assert_eq!(
        format_relative_time("2026-08-27T12:05:00Z", now),
        "in 5 minutes"
    );
    assert_eq!(
        format_relative_time("2025-06-01T12:00:00Z", now),
        "last year"
    );
    assert_eq!(format_relative_time("not-a-date", now), "");
}

#[test]
fn github_dots_follow_threads_and_others_follow_the_seeded_seen_marks() {
    let mut github = SeenEntry::of(&item(1, "2026-08-27T10:00:00Z"));
    let mut marking = HashSet::new();
    let mut seen = InboxSeen::default();
    assert!(!is_unseen(&github, &seen, &marking));
    github.unread = Some(true);
    github.notification_id = Some("9001".into());
    assert!(is_unseen(&github, &seen, &marking));
    marking.insert("9001".to_owned());
    assert!(!is_unseen(&github, &seen, &marking));
    let mut gitlab_item = item(2, "2026-08-27T10:00:00Z");
    gitlab_item.provider = ForgeId::new("gitlab");
    let gitlab = SeenEntry::of(&gitlab_item);
    assert!(!is_unseen(&gitlab, &seen, &marking));
    seen.seeded = true;
    assert!(is_unseen(&gitlab, &seen, &marking));
    let at = parse_time_ms("2026-08-27T10:00:00Z").expect("a fixed time");
    seen.items.insert(gitlab.key.clone(), at);
    assert!(!is_unseen(&gitlab, &seen, &marking));
    seen.items.insert(gitlab.key.clone(), at - 1);
    assert!(is_unseen(&gitlab, &seen, &marking));
}

#[test]
fn marking_sends_unread_threads_in_batches_and_seen_marks_for_the_rest() {
    let threads = (0..150)
        .map(|n| {
            let mut entry = SeenEntry::of(&item(n, "2026-08-27T10:00:00Z"));
            entry.unread = Some(true);
            entry.notification_id = Some(format!("t{}", n % 120));
            entry
        })
        .collect::<Vec<_>>();
    let mut gitlab_item = item(7, "2026-08-27T10:00:00Z");
    gitlab_item.provider = ForgeId::new("gitlab");
    let mut entries = threads;
    entries.push(SeenEntry::of(&gitlab_item));
    let plan = mark_plan(&entries, &HashSet::from(["t0".to_owned()]));
    assert_eq!(
        plan.threads.iter().map(Vec::len).collect::<Vec<_>>(),
        [100, 19]
    );
    assert_eq!(
        plan.seen,
        [(
            "gitlab:acme/web:issue:7".to_owned(),
            "2026-08-27T10:00:00Z".to_owned()
        )]
    );
    assert_eq!(
        mark_error(3, 1, 2, Some("rate limited"), None).as_deref(),
        Some("Marked 1 of 3 as read; 2 failed: rate limited")
    );
    assert_eq!(
        mark_error(1, 0, 1, Some("gone"), Some("disk")).as_deref(),
        Some("Could not mark as read: gone Could not save read status: disk")
    );
    assert_eq!(mark_error(2, 2, 0, None, None), None);
}

#[test]
fn empty_list_words_follow_the_search_filters_and_projects() {
    assert_eq!(
        empty_list_text(InboxSource::Gitlab, true, true, true, false),
        "No matching issues or merge requests"
    );
    assert_eq!(
        empty_list_text(InboxSource::Gitlab, false, true, true, false),
        "Nothing needs your attention"
    );
    assert_eq!(
        empty_list_text(InboxSource::Github, false, true, false, false),
        "No issues or pull requests match these filters"
    );
    assert_eq!(
        empty_list_text(InboxSource::Github, false, false, false, true),
        "Open a project to fill the inbox"
    );
    assert_eq!(
        provider_error_text(InboxSource::Github, "GitHub is down"),
        "GitHub is down"
    );
    assert_eq!(
        provider_error_text(InboxSource::Gitlab, "timeout"),
        "GitLab: timeout"
    );
}
