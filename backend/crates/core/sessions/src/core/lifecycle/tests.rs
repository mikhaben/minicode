use super::*;
use crate::core::fixtures::value;
use minicode_protocol::sessions::{LinkedWorkItem, WorkItemKind};

#[test]
fn an_update_changes_only_what_the_patch_names() {
    let mut current = value("s1", Vec::new());
    current.revision = 7;
    current.updated_at = 500;
    let link = LinkedWorkItem {
        kind: WorkItemKind::Issue,
        repo: "fixture/repo".to_owned(),
        number: 1,
        url: "https://github.com/fixture/repo/issues/1".to_owned(),
    };
    let patch = SessionPatch {
        title: Some("  claude · Renamed \n".to_owned()),
        archived: Some(true),
        linked_work_item: Some(Some(link.clone())),
        ..SessionPatch::default()
    };
    let next = updated(&current, 7, &patch, &Actor::user(), 1_000);
    assert_eq!((next.revision, next.updated_at), (8, 500));
    assert_eq!(next.session.title, "claude · Renamed");
    assert!(next.archived);
    assert_eq!(next.archived_at, Some(1_000));
    assert_eq!(next.session.linked_work_item, Some(link));
    assert_eq!(next.session.model, current.session.model);

    let retitled = SessionPatch {
        title: Some("Again".to_owned()),
        ..SessionPatch::default()
    };
    let next = updated(&next, 8, &retitled, &Actor::user(), 2_000);
    assert!(next.archived);
    assert_eq!(
        next.archived_at,
        Some(1_000),
        "a rename re-dates the archive"
    );
    assert!(next.session.linked_work_item.is_some());

    let clear = SessionPatch {
        linked_work_item: Some(None),
        automation_id: Some("nightly".to_owned()),
        ..SessionPatch::default()
    };
    let next = updated(&next, 9, &clear, &Actor::user(), 3_000);
    assert_eq!(next.session.linked_work_item, None);
    assert_eq!(next.session.automation_id.as_deref(), Some("nightly"));
    assert_eq!(next.revision, 10);
    let unarchive = SessionPatch {
        archived: Some(false),
        ..SessionPatch::default()
    };
    let next = updated(&next, 10, &unarchive, &Actor::user(), 4_000);
    assert_eq!((next.archived, next.archived_at), (false, None));
}

#[test]
fn only_a_non_user_archive_names_who_did_it() {
    let current = value("s1", Vec::new());
    let archive = SessionPatch {
        archived: Some(true),
        ..SessionPatch::default()
    };
    let by_user = updated(&current, 1, &archive, &Actor::user(), 1_000);
    assert_eq!(by_user.archived_by, None);
    let by_job = updated(&current, 1, &archive, &Actor::daemon(), 1_000);
    assert_eq!(by_job.archived_by, Some(Actor::daemon()));
    let by_agent = updated(&current, 1, &archive, &Actor::agent("parent"), 1_000);
    assert_eq!(by_agent.archived_by, Some(Actor::agent("parent")));
    let unarchive = SessionPatch {
        archived: Some(false),
        ..SessionPatch::default()
    };
    let back = updated(&by_job, 2, &unarchive, &Actor::user(), 2_000);
    assert_eq!(back.archived_by, None);
}

#[test]
fn a_stop_is_over_once_nothing_runs() {
    assert_eq!(stop_outcome(true, false, false), None);
    assert_eq!(stop_outcome(true, true, false), None);
    assert_eq!(stop_outcome(false, true, false), None);
    assert_eq!(stop_outcome(false, false, false), Some(true));
    assert_eq!(stop_outcome(false, true, true), Some(false));
}
