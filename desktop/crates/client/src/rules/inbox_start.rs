use minicode_display::github::{github_url, valid_number, valid_repo};
use minicode_protocol::inbox::{InboxItem, InboxKind, InboxLabel};
use minicode_protocol::sessions::{LinkedWorkItem, WorkItemKind};

use super::inbox::item_ref;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InboxCard {
    pub provider: String,
    pub kind: InboxKind,
    pub identifier: String,
    pub title: String,
    pub url: String,
    pub source: String,
    pub labels: Vec<InboxLabel>,
    pub prompt: String,
}

fn provider_label(provider: &str) -> Option<&'static str> {
    match provider {
        "github" => Some("GitHub"),
        "gitlab" => Some("GitLab"),
        _ => None,
    }
}

pub fn start_draft(item: &InboxItem) -> String {
    let gitlab = item.provider.as_str() == "gitlab";
    let provider = if gitlab { "GitLab" } else { "GitHub" };
    let kind = match (item.kind, gitlab) {
        (InboxKind::Pr, true) => "merge request",
        (InboxKind::Pr, false) => "pull request",
        _ => "issue",
    };
    let title = match item.title.trim() {
        "" => format!("{provider} {kind} #{}", item.number),
        title => title.to_owned(),
    };
    let mut lines = vec![
        format!("Work on this {provider} {kind}:"),
        String::new(),
        format!("#{} {title}", item.number),
    ];
    let url = item.url.trim();
    if !url.is_empty() {
        lines.push(url.to_owned());
    }
    format!("{}\n", lines.join("\n"))
}

pub fn composer_card(item: &InboxItem) -> InboxCard {
    let identifier = item_ref(item);
    InboxCard {
        provider: item.provider.as_str().to_owned(),
        kind: item.kind,
        title: match item.title.trim() {
            "" => identifier.clone(),
            title => title.to_owned(),
        },
        identifier,
        url: item.url.trim().to_owned(),
        source: item.repo.clone(),
        labels: item.labels.iter().take(2).cloned().collect(),
        prompt: start_draft(item).trim_end().to_owned(),
    }
}

impl InboxCard {
    pub fn kind_label(&self) -> &'static str {
        match (self.kind, self.provider.as_str()) {
            (InboxKind::Pr, "gitlab") => "Merge request",
            (InboxKind::Pr, _) => "Pull request",
            _ => "Issue",
        }
    }

    pub fn provider_label(&self) -> Option<&'static str> {
        provider_label(&self.provider)
    }

    pub fn open_label(&self) -> String {
        match self.provider_label() {
            Some(provider) => format!(
                "Open {} {} in {provider}",
                self.kind_label(),
                self.identifier
            ),
            None => format!("Open {}", self.title),
        }
    }

    pub fn remove_label(&self) -> String {
        match self.provider_label() {
            Some(_) => format!("Remove {} {}", self.kind_label(), self.identifier),
            None => format!("Remove {}", self.title),
        }
    }
}

pub fn compose_message(card: Option<&InboxCard>, text: &str) -> String {
    let prompt = card.map_or("", |card| card.prompt.trim());
    let note = text.trim();
    match (prompt.is_empty(), note.is_empty()) {
        (true, _) => note.to_owned(),
        (false, true) => prompt.to_owned(),
        (false, false) => format!("{prompt}\n\n{note}"),
    }
}

pub fn start_title(item: &InboxItem) -> String {
    format!("#{} {}", item.number, item.title)
}

pub fn linked_work_item(item: &InboxItem) -> Option<LinkedWorkItem> {
    let kind = match item.kind {
        InboxKind::Pr => WorkItemKind::Pr,
        InboxKind::Issue => WorkItemKind::Issue,
        _ => return None,
    };
    if item.provider.as_str() != "github" || !valid_number(item.number) || !valid_repo(&item.repo) {
        return None;
    }
    let url = match item.url.as_str() {
        "" => github_url(&item.repo, kind, item.number),
        url => url.to_owned(),
    };
    Some(LinkedWorkItem {
        kind,
        repo: item.repo.clone(),
        number: item.number,
        url,
    })
}

pub fn linked_item_key(linked: &LinkedWorkItem) -> String {
    format!(
        "github:{}:{}:{}",
        linked.repo.trim().to_lowercase(),
        match linked.kind {
            WorkItemKind::Pr => InboxKind::Pr,
            _ => InboxKind::Issue,
        }
        .as_str(),
        linked.number
    )
}

pub fn matches_linked(item: &InboxItem, linked: &LinkedWorkItem) -> bool {
    let kind = match item.kind {
        InboxKind::Pr => WorkItemKind::Pr,
        InboxKind::Issue => WorkItemKind::Issue,
        _ => return false,
    };
    item.provider.as_str() == "github"
        && kind == linked.kind
        && item.number == linked.number
        && item.repo.trim().eq_ignore_ascii_case(linked.repo.trim())
}

pub fn ask_key(item: &InboxItem) -> String {
    let provider = item.provider.as_str();
    let url = item.url.trim();
    let parsed = url
        .split_once("://")
        .filter(|(scheme, _)| !scheme.is_empty())
        .map(|(_, rest)| {
            let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            let host = rest[..end].to_lowercase();
            let path = rest[end..].split(['?', '#']).next().unwrap_or_default();
            let path = path.strip_suffix('/').unwrap_or(path).to_lowercase();
            (host, path)
        })
        .filter(|(host, _)| !host.is_empty());
    match parsed {
        Some((host, path)) => format!("{provider}:{host}:{path}"),
        None => {
            let repo = match item.repo.trim().to_lowercase() {
                repo if repo.is_empty() => "unknown".to_owned(),
                repo => repo,
            };
            let kind = match item.kind {
                InboxKind::Pr => "pr",
                InboxKind::Issue => "issue",
                _ => "unknown",
            };
            format!("{provider}:{repo}:{kind}:{}", item.number)
        }
    }
}

#[cfg(test)]
mod tests;
