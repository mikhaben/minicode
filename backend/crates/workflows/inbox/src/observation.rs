use std::collections::{HashMap, HashSet};

use sha2::{Digest, Sha256};
use url::Url;

use minicode_display::paths::path_key;
use minicode_forges::Forges;
use minicode_forges::helpers::parse_timestamp_ms;
use minicode_protocol::ForgeId;
use minicode_protocol::inbox::InboxItem;

use super::work_items::Listing;

const MAX_EVENT_KEY: usize = 400;

pub(crate) type Watermarks = HashMap<(ForgeId, String), i64>;

pub(crate) const CREATION_SLACK_MS: i64 = 300_000;

pub(crate) fn revision_ms(item: &InboxItem) -> Option<i64> {
    parse_timestamp_ms(&item.updated_at)
}

pub(crate) fn project_id(item: &InboxItem) -> String {
    let path = &item.project_path;
    if !path.trim().is_empty() && path != "~" && !path.starts_with("remote://") {
        return format!("local:{}", path_key(path));
    }
    if let Ok(url) = Url::parse(&item.url) {
        let trimmed = item.repo.trim_matches('/');
        let repo = trimmed.strip_suffix(".git").unwrap_or(trimmed);
        if matches!(url.scheme(), "http" | "https" | "ssh" | "git")
            && url.host_str().is_some_and(|host| !host.is_empty())
            && repo.contains('/')
        {
            return format!(
                "repository:{}/{}",
                host_and_port(&url).to_lowercase(),
                repo.to_lowercase()
            );
        }
    }
    format!(
        "repository:{}:{}",
        item.provider.as_str(),
        item.repo.to_lowercase()
    )
}

pub(crate) fn project_name(item: &InboxItem) -> String {
    nonempty(Some(item.repo.as_str()))
        .or(nonempty(Some(basename(&item.project_path))))
        .unwrap_or(&item.project_path)
        .to_owned()
}

fn nonempty(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.is_empty())
}

fn host_and_port(url: &Url) -> String {
    match (url.host_str(), url.port()) {
        (Some(host), Some(port)) => format!("{host}:{port}"),
        (Some(host), None) => host.to_owned(),
        (None, _) => String::new(),
    }
}

fn basename(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    trimmed.rsplit('/').next().unwrap_or(trimmed)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Observed {
    pub changed: Vec<usize>,
    pub appeared: Vec<usize>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Tracker {
    revisions: HashMap<String, i64>,
    primed: HashSet<ForgeId>,
    scope: Option<String>,
}

impl Tracker {
    pub(crate) fn observe(
        &mut self,
        forges: &Forges,
        items: &[InboxItem],
        scope: &str,
        failed: &[ForgeId],
        watermarks: &Watermarks,
    ) -> Observed {
        if self.scope.as_deref() != Some(scope) {
            self.primed.clear();
        }
        self.scope = Some(scope.to_owned());
        let mut observed = Observed::default();
        for (index, item) in items.iter().enumerate() {
            if failed.contains(&item.provider) {
                continue;
            }
            let Some(updated) = revision_ms(item) else {
                continue;
            };
            let tuple = (project_id(item), item.kind.as_str(), item.number);
            let key = serde_json::to_string(&tuple).unwrap_or_default();
            let previous = self.revisions.get(&key).copied();
            let created_since = || {
                let mark = watermarks.get(&(item.provider, path_key(&item.project_path)))?;
                let created = parse_timestamp_ms(item.created_at.as_deref()?)?;
                Some(created >= mark.saturating_sub(CREATION_SLACK_MS))
            };
            if previous.is_none() && created_since() == Some(true) {
                observed.appeared.push(index);
                observed.changed.push(index);
            } else if self.primed.contains(&item.provider) {
                match previous {
                    None => observed.changed.push(index),
                    Some(previous) if updated > previous => observed.changed.push(index),
                    Some(_) => {}
                }
            }
            self.revisions
                .insert(key, previous.unwrap_or(0).max(updated));
        }
        for forge in forges.iter() {
            let id = forge.descriptor().id;
            if !failed.contains(&id) {
                self.primed.insert(id);
            }
        }
        observed
    }
}

pub(crate) fn event_key(item: &InboxItem) -> String {
    let identity = format!(
        "{}:{}:{}:{}",
        item.provider.as_str(),
        item.kind.as_str(),
        item.repo,
        item.number
    );
    let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || ":_-./".contains(c);
    let mut key = String::new();
    for c in identity.trim().to_lowercase().chars() {
        if allowed(c) {
            key.push(c);
        } else {
            key.extend(std::iter::repeat_n('_', c.len_utf16()));
        }
    }
    key.truncate(MAX_EVENT_KEY);
    key
}

pub(crate) const WATCH_ABSENCE_MS: i64 = 120_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WatchMember {
    pub seen_at: i64,
    pub missing_since: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListedState {
    Failed,
    Partial,
    Capped,
    Whole,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct WatchChange {
    pub appeared: Vec<usize>,
    pub upsert: Vec<(String, WatchMember)>,
    pub remove: Vec<String>,
    pub primed: bool,
}

pub(crate) fn listed_state(forge: ForgeId, listing: &Listing) -> ListedState {
    let list = &listing.list;
    let name = forge.as_str();
    if list.errors.contains_key(name) && !list.items.iter().any(|item| item.provider == forge) {
        ListedState::Failed
    } else if !listing.complete.contains(&forge) {
        ListedState::Partial
    } else if list.capped.contains_key(name) {
        ListedState::Capped
    } else {
        ListedState::Whole
    }
}

pub(crate) fn observe_watch(
    members: &HashMap<String, WatchMember>,
    primed: bool,
    items: &[&InboxItem],
    state: ListedState,
    now: i64,
) -> WatchChange {
    let mut change = WatchChange {
        primed,
        ..WatchChange::default()
    };
    if state == ListedState::Failed || (!primed && state == ListedState::Partial) {
        return change;
    }
    change.primed = true;
    let joined = WatchMember {
        seen_at: now,
        missing_since: None,
    };
    let mut listed = HashSet::new();
    for (index, item) in items.iter().enumerate() {
        let key = event_key(item);
        if !listed.insert(key.clone()) {
            continue;
        }
        match members.get(&key) {
            Some(member) if member.missing_since.is_some() => {
                let returned = WatchMember {
                    missing_since: None,
                    ..*member
                };
                change.upsert.push((key, returned));
            }
            Some(_) => {}
            None => {
                if primed {
                    change.appeared.push(index);
                }
                change.upsert.push((key, joined));
            }
        }
    }
    if state != ListedState::Whole {
        return change;
    }
    for (key, member) in members {
        if listed.contains(key) {
            continue;
        }
        match member.missing_since {
            None => change.upsert.push((
                key.clone(),
                WatchMember {
                    missing_since: Some(now),
                    ..*member
                },
            )),
            Some(since) if now.saturating_sub(since) >= WATCH_ABSENCE_MS => {
                change.remove.push(key.clone());
            }
            Some(_) => {}
        }
    }
    change
}

pub(crate) fn watch_event_key(event: &str, seen_at: i64, item: &InboxItem) -> String {
    let mut key = format!("{event}:{seen_at}:{}", event_key(item));
    key.truncate(MAX_EVENT_KEY);
    key
}

pub(crate) fn banner_id(project: &str, items: &[&InboxItem]) -> String {
    let revisions: Vec<(&str, &str, u64, &str)> = items
        .iter()
        .map(|item| {
            (
                project,
                item.kind.as_str(),
                item.number,
                item.updated_at.as_str(),
            )
        })
        .collect();
    let json = match revisions.as_slice() {
        [one] => serde_json::to_string(one),
        many => serde_json::to_string(many),
    }
    .unwrap_or_default();
    format!("inbox:{}", hex::encode(Sha256::digest(json.as_bytes())))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use minicode_forges::forge::{EventWords, ForgeCaps, ItemLinks};
    use minicode_forges::{CodeHost, Forge, ForgeDescriptor, WorkItemSource};
    use minicode_protocol::automations::AutomationTriggerKind;
    use serde_json::json;
    use tokio_util::sync::CancellationToken;

    use super::*;

    const GITLAB: ForgeId = ForgeId::new("gitlab");

    struct Named;

    impl Forge for Named {
        fn descriptor(&self) -> &ForgeDescriptor {
            static DESCRIPTOR: ForgeDescriptor = ForgeDescriptor {
                id: GITLAB,
                label: "GitLab",
                short_label: "GitLab",
                caps: ForgeCaps {
                    configure: false,
                    diff: false,
                    item: false,
                    cached_views: false,
                    search_lists: false,
                    notifications: false,
                    poll_on_configure: false,
                },
                events: EventWords {
                    trigger: AutomationTriggerKind::Gitlab,
                    issue: Some("issue_opened"),
                    pr: Some("merge_request_opened"),
                    draft_pr: None,
                    review_requested: None,
                    assigned_to_me: None,
                    pr_noun: "merge request",
                },
            };
            &DESCRIPTOR
        }
        fn tracker(&self) -> Option<&dyn WorkItemSource> {
            None
        }
        fn code_host(&self) -> Option<&dyn CodeHost> {
            None
        }
        fn links(&self) -> Option<&dyn ItemLinks> {
            None
        }
    }

    const ABSENT: i64 = WATCH_ABSENCE_MS;

    fn member(seen_at: i64, missing_since: Option<i64>) -> WatchMember {
        WatchMember {
            seen_at,
            missing_since,
        }
    }

    fn applied(
        mut members: HashMap<String, WatchMember>,
        change: &WatchChange,
    ) -> HashMap<String, WatchMember> {
        members.extend(change.upsert.iter().cloned());
        for key in &change.remove {
            members.remove(key);
        }
        members
    }

    fn known(item: &InboxItem, value: WatchMember) -> HashMap<String, WatchMember> {
        HashMap::from([(event_key(item), value)])
    }

    #[test]
    fn a_first_whole_or_capped_list_records_silently() {
        let item = issue(1, "2026-10-08T00:00:00Z");
        for state in [ListedState::Whole, ListedState::Capped] {
            let change = observe_watch(&HashMap::new(), false, &[&item], state, 7);
            assert_eq!(
                change,
                WatchChange {
                    appeared: Vec::new(),
                    upsert: vec![(event_key(&item), member(7, None))],
                    remove: Vec::new(),
                    primed: true,
                }
            );
            let empty = observe_watch(&HashMap::new(), false, &[], state, 7);
            assert_eq!(
                empty,
                WatchChange {
                    primed: true,
                    ..WatchChange::default()
                }
            );
        }
    }

    #[test]
    fn a_first_partial_or_failed_list_stores_nothing() {
        let item = issue(1, "2026-10-08T00:00:00Z");
        for state in [ListedState::Partial, ListedState::Failed] {
            let change = observe_watch(&HashMap::new(), false, &[&item], state, 7);
            assert_eq!(change, WatchChange::default());
        }
    }

    #[test]
    fn a_primed_list_fires_a_new_item_unless_it_failed() {
        let item = issue(1, "2026-10-08T00:00:00Z");
        for state in [
            ListedState::Whole,
            ListedState::Capped,
            ListedState::Partial,
        ] {
            let change = observe_watch(&HashMap::new(), true, &[&item], state, 7);
            assert_eq!(change.appeared, [0], "{state:?}");
            assert_eq!(change.upsert, [(event_key(&item), member(7, None))]);
            assert!(change.primed);
        }
        let old = known(&item, member(1, None));
        let failed = observe_watch(&old, true, &[&item], ListedState::Failed, 7);
        assert_eq!(
            failed,
            WatchChange {
                primed: true,
                ..WatchChange::default()
            }
        );
    }

    #[test]
    fn a_member_coming_back_fires_nothing_and_keeps_its_time() {
        let item = issue(1, "2026-10-08T00:00:00Z");
        let missing = known(&item, member(3, Some(5)));
        for state in [
            ListedState::Whole,
            ListedState::Capped,
            ListedState::Partial,
        ] {
            let change = observe_watch(&missing, true, &[&item], state, 7);
            assert!(change.appeared.is_empty(), "{state:?}");
            assert_eq!(change.upsert, [(event_key(&item), member(3, None))]);
        }
        let listed = known(&item, member(3, None));
        let change = observe_watch(&listed, true, &[&item], ListedState::Whole, 7);
        assert!(change.upsert.is_empty(), "a listed member writes nothing");
    }

    #[test]
    fn only_a_whole_list_counts_a_member_absent() {
        let item = issue(1, "2026-10-08T00:00:00Z");
        for missing_since in [None, Some(1)] {
            let old = known(&item, member(1, missing_since));
            for state in [ListedState::Capped, ListedState::Partial] {
                let change = observe_watch(&old, true, &[], state, 1 + ABSENT);
                assert!(change.upsert.is_empty() && change.remove.is_empty());
            }
        }
    }

    #[test]
    fn a_full_cycle_removes_after_the_absence_and_a_return_fires_once() {
        let item = issue(1, "2026-10-08T00:00:00Z");
        let t = 1_000;
        let key = event_key(&item);
        let list = |members: &HashMap<_, _>, items: &[&InboxItem], now| {
            observe_watch(members, true, items, ListedState::Whole, now)
        };
        let mut members = HashMap::from([(key.clone(), member(1, None))]);

        let change = list(&members, &[], t);
        assert_eq!(change.upsert, [(key.clone(), member(1, Some(t)))]);
        members = applied(members, &change);

        let change = list(&members, &[], t + ABSENT - 1);
        assert_eq!(
            change,
            WatchChange {
                primed: true,
                ..WatchChange::default()
            }
        );
        assert!(members.contains_key(&key));

        let change = list(&members, &[], t + ABSENT);
        assert_eq!(change.remove.as_slice(), std::slice::from_ref(&key));
        members = applied(members, &change);
        assert!(members.is_empty());

        let back = t + ABSENT + 1;
        let change = list(&members, &[&item], back);
        assert_eq!(change.appeared, [0]);
        members = applied(members, &change);
        assert_eq!(members[&key], member(back, None));

        let change = list(&members, &[&item], back + 1);
        assert!(change.appeared.is_empty());
    }

    #[test]
    fn an_item_listed_twice_fires_once() {
        let item = issue(1, "2026-10-08T00:00:00Z");
        let change = observe_watch(
            &HashMap::new(),
            true,
            &[&item, &item],
            ListedState::Whole,
            7,
        );
        assert_eq!(change.appeared, [0]);
        assert_eq!(change.upsert.len(), 1);
    }

    #[test]
    fn a_watch_key_keeps_its_prefix_on_a_long_repository() {
        let mut item = issue(1, "2026-10-08T00:00:00Z");
        item.repo = format!("group/{}", "r".repeat(500));
        let first = watch_event_key("review_requested", 11, &item);
        let second = watch_event_key("review_requested", 22, &item);
        assert!(first.starts_with("review_requested:11:gitlab:issue:group/"));
        assert_eq!(first.len(), MAX_EVENT_KEY);
        assert_ne!(first, second);
    }

    #[test]
    fn a_listing_says_how_much_of_a_forges_list_it_holds() {
        let mut listing = Listing {
            complete: vec![GITLAB],
            ..Listing::default()
        };
        assert_eq!(listed_state(GITLAB, &listing), ListedState::Whole);
        listing
            .list
            .capped
            .insert("gitlab".to_owned(), "capped".to_owned());
        assert_eq!(listed_state(GITLAB, &listing), ListedState::Capped);
        listing.complete.clear();
        assert_eq!(listed_state(GITLAB, &listing), ListedState::Partial);
        listing
            .list
            .errors
            .insert("gitlab".to_owned(), "broke".to_owned());
        assert_eq!(listed_state(GITLAB, &listing), ListedState::Failed);
        listing.list.items.push(issue(1, "2026-10-08T00:00:00Z"));
        assert_eq!(listed_state(GITLAB, &listing), ListedState::Partial);
    }

    #[test]
    fn a_watermark_belongs_to_its_project() {
        let forges = Forges::new(vec![Arc::new(Named)], CancellationToken::new());
        let mark = parse_timestamp_ms("2026-10-08T00:00:00Z").unwrap();
        let watermarks = HashMap::from([((GITLAB, path_key("/old")), mark)]);
        let mut tracker = Tracker::default();
        let mut in_old = issue(1, "2026-10-08T06:00:00Z");
        in_old.project_path = "/old".to_owned();
        let mut in_new = issue(2, "2026-10-08T06:00:00Z");
        in_new.project_path = "/new".to_owned();
        let observed = tracker.observe(&forges, &[in_old, in_new], "list", &[], &watermarks);
        assert_eq!(observed.appeared, [0]);
    }

    fn issue(number: u64, created: &str) -> InboxItem {
        serde_json::from_value(json!({
            "provider": "gitlab", "kind": "issue", "number": number, "title": "issue", "url": "",
            "state": "open", "updatedAt": "2026-10-08T12:00:00Z", "labels": [], "assignees": [],
            "draft": false, "repo": "group/project", "projectPath": "", "createdAt": created,
        }))
        .unwrap()
    }

    #[test]
    fn an_old_item_entering_the_window_does_not_appear() {
        let forges = Forges::new(vec![Arc::new(Named)], CancellationToken::new());
        let watermark = parse_timestamp_ms("2026-10-08T00:00:00Z").unwrap();
        let watermarks = HashMap::from([((GITLAB, path_key("")), watermark)]);
        let mut tracker = Tracker::default();
        let primed = tracker.observe(&forges, &[], "assigned", &[], &watermarks);
        assert!(primed.appeared.is_empty());
        let items = [
            issue(1, "2025-01-01T00:00:00Z"),
            issue(2, "2026-10-08T06:00:00Z"),
        ];
        let observed = tracker.observe(&forges, &items, "assigned", &[], &watermarks);
        assert_eq!(observed.appeared, [1]);
        assert_eq!(observed.changed, [0, 1]);
    }
}
