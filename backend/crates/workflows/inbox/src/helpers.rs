use std::cmp::Ordering;
use std::collections::HashMap;

use minicode_display::paths::path_key;
use minicode_forges::helpers::{locale_cmp, normalize_project_path, timestamp_ms};
use minicode_protocol::inbox::InboxItem;

pub(crate) fn same_project_path(a: &str, b: &str) -> bool {
    path_key(a) == path_key(b)
}

pub(crate) fn inbox_identity_key(item: &InboxItem) -> String {
    let repo = item.repo.trim().to_lowercase();
    if !repo.is_empty() {
        return format!("{repo}:{}:{}", item.kind.as_str(), item.number);
    }
    let url = item.url.trim().to_lowercase();
    if !url.is_empty() {
        return url;
    }
    format!("{}:{}", item.kind.as_str(), item.number)
}

pub(crate) fn inbox_item_key(item: &InboxItem) -> String {
    format!("{}:{}", item.provider.as_str(), inbox_identity_key(item))
}

pub(crate) fn dedupe_inbox_items(items: Vec<InboxItem>, preferred: &[String]) -> Vec<InboxItem> {
    let mut rank = HashMap::new();
    for (index, path) in preferred.iter().enumerate() {
        rank.entry(normalize_project_path(path)).or_insert(index);
    }
    let rank_of = |item: &InboxItem| {
        rank.get(&normalize_project_path(&item.project_path))
            .copied()
            .unwrap_or(usize::MAX)
    };
    let mut order = Vec::new();
    let mut best: HashMap<String, InboxItem> = HashMap::new();
    for item in items {
        let key = inbox_item_key(&item);
        let better = match best.get(&key) {
            None => {
                order.push(key.clone());
                true
            }
            Some(current) => {
                let (next, now) = (rank_of(&item), rank_of(current));
                if next == now {
                    locale_cmp(&item.project_path, &current.project_path) == Ordering::Less
                } else {
                    next < now
                }
            }
        };
        if better {
            best.insert(key, item);
        }
    }
    let kept = order
        .into_iter()
        .filter_map(|key| best.remove(&key))
        .collect();
    sort_inbox_items(kept)
}

pub(crate) fn sort_inbox_items(mut items: Vec<InboxItem>) -> Vec<InboxItem> {
    items.sort_by(|a, b| {
        timestamp_ms(&b.updated_at)
            .cmp(&timestamp_ms(&a.updated_at))
            .then_with(|| {
                if a.project_path == b.project_path {
                    Ordering::Equal
                } else {
                    locale_cmp(&a.project_path, &b.project_path)
                }
            })
            .then_with(|| {
                if a.kind == b.kind {
                    Ordering::Equal
                } else {
                    locale_cmp(a.kind.as_str(), b.kind.as_str())
                }
            })
            .then_with(|| b.number.cmp(&a.number))
    });
    items
}

pub(crate) fn group_projects_by_repo(resolved: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut seen = std::collections::HashSet::new();
    let mut grouped = Vec::new();
    for (path, repo) in resolved {
        let repo = repo.trim().to_owned();
        let key = if repo.is_empty() {
            format!("path:{}", normalize_project_path(&path))
        } else {
            repo.to_lowercase()
        };
        if seen.insert(key) {
            grouped.push((path, repo));
        }
    }
    grouped
}

pub(crate) fn unique_project_paths<'a>(paths: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut unique = Vec::new();
    for path in paths {
        let path = normalize_project_path(path);
        if !path.is_empty() && seen.insert(path.clone()) {
            unique.push(path);
        }
    }
    unique
}
