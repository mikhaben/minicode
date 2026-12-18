use minicode_protocol::inbox::{InboxItem, InboxKind};
use minicode_protocol::settings::{
    NotificationCategory, NotificationSource, NotificationSourceKind,
};

use crate::rules::paths::{path_key, project_name};
use minicode_display::paths::looks_like_project;

const REPOSITORY_SCHEMES: [&str; 4] = ["http", "https", "ssh", "git"];

pub fn local_project(path: &str) -> NotificationSource {
    NotificationSource {
        id: format!("local:{}", path_key(path)),
        name: project_name(path).to_owned(),
        detail: path.to_owned(),
        kind: NotificationSourceKind::Local,
        paths: vec![path.to_owned()],
    }
}

pub fn known_catalog(catalog: &[NotificationSource]) -> Vec<NotificationSource> {
    catalog
        .iter()
        .filter(|project| project.kind != NotificationSourceKind::Unknown)
        .cloned()
        .collect()
}

fn holds(project: &NotificationSource, key: &str) -> bool {
    project.paths.iter().any(|path| path_key(path) == key)
}

pub fn known_project(catalog: &[NotificationSource], path: &str) -> Option<NotificationSource> {
    if !looks_like_project(path) {
        return None;
    }
    let key = path_key(path);
    Some(
        known_catalog(catalog)
            .into_iter()
            .find(|project| holds(project, key))
            .unwrap_or_else(|| local_project(path)),
    )
}

pub fn known_selection(
    catalog: &[NotificationSource],
    paths: &[String],
) -> Vec<NotificationSource> {
    let mut requested: Vec<&str> = Vec::new();
    for path in paths.iter().filter(|path| looks_like_project(path)) {
        if !requested
            .iter()
            .any(|seen| path_key(seen) == path_key(path))
        {
            requested.push(path);
        }
    }
    let mut projects: Vec<NotificationSource> = known_catalog(catalog)
        .into_iter()
        .filter(|project| {
            project.paths.is_empty() || requested.iter().any(|path| holds(project, path_key(path)))
        })
        .collect();
    for path in requested {
        let Some(project) = known_project(catalog, path) else {
            continue;
        };
        match projects.iter_mut().find(|known| known.id == project.id) {
            Some(known) => *known = project,
            None => projects.push(project),
        }
    }
    projects
}

pub fn remembered(
    catalog: &[NotificationSource],
    projects: &[NotificationSource],
) -> Option<Vec<NotificationSource>> {
    let current = known_catalog(catalog);
    let mut next = current.clone();
    for project in projects {
        match next.iter_mut().find(|known| known.id == project.id) {
            Some(known) => {
                let mut paths = known.paths.clone();
                for path in &project.paths {
                    if !paths.contains(path) {
                        paths.push(path.clone());
                    }
                }
                *known = NotificationSource {
                    paths,
                    ..project.clone()
                };
            }
            None => next.push(project.clone()),
        }
    }
    (next != current).then_some(next)
}

pub fn inbox_item_project(item: &InboxItem) -> NotificationSource {
    inbox_project(
        item.provider.as_str(),
        &item.repo,
        &item.url,
        Some(&item.project_path),
    )
}

pub fn inbox_category(kind: InboxKind) -> NotificationCategory {
    match kind {
        InboxKind::Pr => NotificationCategory::PullRequests,
        _ => NotificationCategory::Issues,
    }
}

pub fn inbox_project(
    provider: &str,
    repo: &str,
    url: &str,
    project_path: Option<&str>,
) -> NotificationSource {
    if let Some(path) = project_path.filter(|path| looks_like_project(path)) {
        let name = if repo.is_empty() {
            project_name(path).to_owned()
        } else {
            repo.to_owned()
        };
        return NotificationSource {
            name,
            kind: NotificationSourceKind::Repository,
            ..local_project(path)
        };
    }
    repository_project(url, repo).unwrap_or_else(|| NotificationSource {
        id: format!("repository:{provider}:{}", repo.to_lowercase()),
        name: repo.to_owned(),
        detail: provider.to_owned(),
        kind: NotificationSourceKind::Repository,
        paths: Vec::new(),
    })
}

fn repository_project(remote: &str, repo: &str) -> Option<NotificationSource> {
    let scp;
    let source = if remote.contains("://") {
        remote
    } else {
        let (left, path) = remote.split_once(':')?;
        let host = left.rsplit('@').next()?;
        if host.is_empty() || host.contains('/') || path.is_empty() {
            return None;
        }
        scp = format!("ssh://{host}/{path}");
        &scp
    };
    let url = url::Url::parse(source).ok()?;
    if !REPOSITORY_SCHEMES.contains(&url.scheme()) || url.host_str().is_none_or(str::is_empty) {
        return None;
    }
    let trimmed = repo.trim_matches('/');
    let name = trimmed.strip_suffix(".git").unwrap_or(trimmed);
    if !name.contains('/') {
        return None;
    }
    let host = url[url::Position::BeforeHost..url::Position::AfterPort].to_lowercase();
    Some(NotificationSource {
        id: format!("repository:{host}/{}", name.to_lowercase()),
        name: name.to_owned(),
        detail: host,
        kind: NotificationSourceKind::Repository,
        paths: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_its_own_project_until_the_catalog_names_it() {
        let named = NotificationSource {
            id: "repository:github.com/me/app".into(),
            name: "me/app".into(),
            detail: "github.com".into(),
            kind: NotificationSourceKind::Repository,
            paths: vec!["/work/app".into()],
        };
        assert_eq!(
            known_project(&[], "/work/app/").map(|project| project.id),
            Some("local:/work/app".to_owned())
        );
        assert_eq!(
            known_project(std::slice::from_ref(&named), "/work/app").map(|project| project.id),
            Some(named.id.clone())
        );
        assert_eq!(known_project(&[], "/Users/me"), None);
    }

    #[test]
    fn an_inbox_item_reads_its_repository_from_https_or_scp_remotes() {
        let https = inbox_project("github", "Me/App", "https://GitHub.com/Me/App.git", None);
        assert_eq!(https.id, "repository:github.com/me/app");
        assert_eq!(https.name, "Me/App");
        let scp = inbox_project(
            "gitlab",
            "team/tool.git",
            "git@gitlab.com:team/tool.git",
            None,
        );
        assert_eq!(scp.id, "repository:gitlab.com/team/tool");
        let bare = inbox_project("linear", "Board", "not a url", None);
        assert_eq!(bare.id, "repository:linear:board");
        let unnamed = inbox_project("github", "", "https://github.com/me/app", None);
        assert_eq!(
            unnamed.id, "repository:github:",
            "an empty repo never reads the url path"
        );
    }

    #[test]
    fn an_inbox_item_belongs_to_its_folder_or_its_repository_and_its_kind_names_the_category() {
        let item = |path: &str, kind| InboxItem {
            provider: minicode_protocol::ForgeId::new("github"),
            kind,
            repo: "me/app".into(),
            url: "https://github.com/me/app/pull/1".into(),
            project_path: path.into(),
            number: 1,
            title: "Item".into(),
            state: "open".into(),
            updated_at: "2026-08-27T15:00:00Z".into(),
            labels: Vec::new(),
            assignees: Vec::new(),
            draft: false,
            state_reason: None,
            created_at: None,
            attention_reason: None,
            unread: None,
            notification_id: None,
            author: None,
            author_bot: None,
        };
        let local = item("/work/app", InboxKind::Pr);
        assert_eq!(inbox_item_project(&local).id, "local:/work/app");
        assert_eq!(inbox_item_project(&local).name, "me/app");
        assert_eq!(
            inbox_item_project(&item("", InboxKind::Issue)).id,
            "repository:github.com/me/app"
        );
        assert_eq!(
            inbox_category(InboxKind::Pr),
            NotificationCategory::PullRequests
        );
        assert_eq!(
            inbox_category(InboxKind::Issue),
            NotificationCategory::Issues
        );
    }

    #[test]
    fn remembering_merges_paths_and_reports_no_change_as_none() {
        let first = local_project("/work/a");
        let catalog = remembered(&[], std::slice::from_ref(&first)).expect("a new project");
        assert_eq!(remembered(&catalog, &[first]), None);
    }
}
