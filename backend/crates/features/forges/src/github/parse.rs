use serde::Deserialize;
use serde_json::Value;

use super::GITHUB;
use crate::forge::UnreadThread;
use crate::helpers::{array, at, encode_component, is_number, locale_cmp, number, text, truthy};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::inbox::{
    CheckState, DiffFile, GithubAnnotation, GithubCheck, GithubCheckDetails, GithubCheckStep,
    GithubChecks, InboxAssignee, InboxComment, InboxCommit, InboxDiff, InboxItem, InboxKind,
    InboxLabel, InboxQuery, InboxThread, ItemDetails, PrAction, StateFilter, WorkItemKind,
};
mod checks;
#[cfg(test)]
mod tests;

pub(crate) use self::checks::*;

pub(crate) const ISSUE_THREAD_QUERY: &str = "\nquery InboxIssueThread($owner: String!, $name: String!, $number: Int!) {\n  repository(owner: $owner, name: $name) {\n    issue(number: $number) {\n      comments(last: 40) {\n        totalCount\n        nodes {\n          id\n          author { login }\n          body\n          createdAt\n          url\n          isMinimized\n        }\n      }\n    }\n  }\n}\n";
pub(crate) const PR_THREAD_QUERY: &str = "\nquery InboxPullRequestThread($owner: String!, $name: String!, $number: Int!) {\n  repository(owner: $owner, name: $name) {\n    pullRequest(number: $number) {\n      reviewDecision\n      baseRefName\n      headRefName\n      commits(last: 40) {\n        totalCount\n        nodes {\n          commit {\n            oid\n            messageHeadline\n            committedDate\n            url\n            author {\n              name\n              user { login }\n            }\n          }\n        }\n      }\n      comments(last: 40) {\n        totalCount\n        nodes {\n          id\n          author { login }\n          body\n          createdAt\n          url\n          isMinimized\n        }\n      }\n      reviews(last: 40) {\n        totalCount\n        nodes {\n          id\n          author { login }\n          body\n          state\n          submittedAt\n          url\n        }\n      }\n      reviewThreads(last: 20) {\n        totalCount\n        nodes {\n          id\n          isResolved\n          path\n          comments(first: 8) {\n            totalCount\n            nodes {\n              id\n              author { login }\n              body\n              createdAt\n              url\n              path\n              line\n              originalLine\n              isMinimized\n            }\n          }\n        }\n      }\n    }\n  }\n}\n";
pub(crate) const REVIEW_REPLY_MUTATION: &str = "\nmutation InboxReviewReply($threadId: ID!, $body: String!) {\n  addPullRequestReviewThreadReply(input: {\n    pullRequestReviewThreadId: $threadId\n    body: $body\n  }) {\n    comment { url }\n  }\n}\n";

const ANNOTATIONS_PAGE: usize = 100;

pub(crate) fn invalid(message: impl Into<String>) -> BackendError {
    BackendError::new(ErrorCode::Unavailable, message).with_reason("github_invalid_answer")
}

pub(crate) fn bad_input(message: impl Into<String>) -> BackendError {
    BackendError::new(ErrorCode::BadRequest, message)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GithubWorkItem {
    pub kind: WorkItemKind,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: String,
    pub state_reason: String,
    pub created_at: String,
    pub updated_at: String,
    pub labels: Vec<InboxLabel>,
    pub assignees: Vec<InboxAssignee>,
    pub draft: bool,
    pub repo: String,
    pub author: Option<String>,
    pub author_bot: Option<bool>,
}

impl GithubWorkItem {
    pub(crate) fn to_item(&self, project_path: &str) -> InboxItem {
        InboxItem {
            provider: GITHUB,
            kind: InboxKind::from(self.kind),
            number: self.number,
            title: self.title.clone(),
            url: self.url.clone(),
            state: self.state.clone(),
            updated_at: self.updated_at.clone(),
            labels: self.labels.clone(),
            assignees: self.assignees.clone(),
            draft: self.draft,
            repo: self.repo.clone(),
            project_path: project_path.to_owned(),
            state_reason: Some(self.state_reason.clone()),
            created_at: Some(self.created_at.clone()),
            attention_reason: None,
            unread: None,
            notification_id: None,
            author: self.author.clone(),
            author_bot: self.author_bot,
        }
    }
}

pub(crate) fn split_repo(repo: &str) -> Result<(String, String), BackendError> {
    let parts: Vec<&str> = repo.trim().split('/').map(str::trim).collect();
    match parts.as_slice() {
        [owner, name]
            if [owner, name]
                .iter()
                .all(|part| !part.is_empty() && !part.contains(char::is_whitespace)) =>
        {
            Ok(((*owner).to_owned(), (*name).to_owned()))
        }
        _ => Err(invalid("GitHub did not return a repository")),
    }
}

pub(crate) fn repo_name(repo: &str) -> Result<String, BackendError> {
    let (owner, name) = split_repo(repo)?;
    Ok(format!("{owner}/{name}"))
}

pub(crate) fn avatar_url(login: &str) -> String {
    let login = login.trim();
    if login.is_empty() {
        String::new()
    } else {
        format!(
            "https://avatars.githubusercontent.com/{}?s=64",
            encode_component(login)
        )
    }
}

pub(crate) fn parse_repositories(value: &Value) -> Result<Vec<String>, BackendError> {
    let repo = repo_name(&text(value, &["nameWithOwner"]))?;
    let mut result = vec![repo.clone()];
    if at(value, &["parent"]).is_some_and(truthy) {
        let parent = repo_name(&format!(
            "{}/{}",
            text(value, &["parent", "owner", "login"]),
            text(value, &["parent", "name"])
        ))?;
        if repo.to_lowercase() != parent.to_lowercase() {
            result.push(parent);
        }
    }
    Ok(result)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SourceRow {
    number: u64,
    title: String,
    url: String,
    state: String,
    #[serde(default)]
    state_reason: String,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    labels: Vec<SourceLabel>,
    #[serde(default)]
    assignees: Vec<SourceAssignee>,
    #[serde(default)]
    is_draft: bool,
}

#[derive(Deserialize)]
struct SourceLabel {
    name: String,
    #[serde(default)]
    color: String,
}

#[derive(Deserialize)]
struct SourceAssignee {
    login: String,
}

pub(crate) fn parse_work_items(
    value: Value,
    kind: WorkItemKind,
    repo: &str,
) -> Result<Vec<GithubWorkItem>, BackendError> {
    let rows: Vec<SourceRow> =
        serde_json::from_value(value).map_err(|_| invalid("GitHub returned invalid work items"))?;
    Ok(rows
        .into_iter()
        .map(|row| GithubWorkItem {
            kind,
            number: row.number,
            title: row.title,
            url: row.url,
            state: row.state.to_lowercase(),
            state_reason: row.state_reason.to_lowercase(),
            created_at: row.created_at,
            updated_at: row.updated_at,
            labels: row
                .labels
                .into_iter()
                .map(|label| InboxLabel {
                    name: label.name,
                    color: label.color,
                })
                .collect(),
            assignees: row
                .assignees
                .into_iter()
                .map(|assignee| InboxAssignee {
                    avatar_url: avatar_url(&assignee.login),
                    login: assignee.login,
                })
                .collect(),
            draft: row.is_draft,
            repo: repo.to_owned(),
            author: None,
            author_bot: None,
        })
        .collect())
}

pub(crate) const SEARCH_PAGE: u64 = 100;
pub(crate) const SEARCH_RESULTS: u64 = 1_000;
const SEARCH_CAP: &str = "max_inbox_search_results";
pub(crate) const NOTIFICATION_PAGE: usize = 50;
pub(crate) const NOTIFICATION_PAGES: u32 = 2;
pub(crate) const NOTIFICATION_CAP: &str = "max_inbox_unread_notifications";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RepoSearch {
    pub kind: WorkItemKind,
    pub assigned: bool,
    pub review_requested: bool,
    pub noun: &'static str,
}

pub(crate) fn repo_searches(query: &InboxQuery) -> Vec<RepoSearch> {
    let assigned = query.assigned_to_me;
    if query.review_requested {
        return vec![RepoSearch {
            kind: WorkItemKind::Pr,
            assigned,
            review_requested: true,
            noun: "pull requests asking for your review",
        }];
    }
    vec![
        RepoSearch {
            kind: WorkItemKind::Pr,
            assigned,
            review_requested: false,
            noun: if assigned {
                "pull requests assigned to you"
            } else {
                "pull requests"
            },
        },
        RepoSearch {
            kind: WorkItemKind::Issue,
            assigned,
            review_requested: false,
            noun: if assigned {
                "issues assigned to you"
            } else {
                "issues"
            },
        },
    ]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SearchCursor {
    pub page: u64,
    pub searches: Vec<usize>,
}

impl SearchCursor {
    pub(crate) fn text(&self) -> String {
        let searches: Vec<String> = self.searches.iter().map(usize::to_string).collect();
        format!("{}:{}", self.page, searches.join(","))
    }

    pub(crate) fn parse(text: &str, count: usize) -> Result<SearchCursor, BackendError> {
        let invalid = || bad_input(format!("Invalid inbox cursor: {text}"));
        let (page, searches) = text.split_once(':').ok_or_else(invalid)?;
        let page: u64 = page.parse().map_err(|_| invalid())?;
        if page < 2 || (page - 1) * SEARCH_PAGE >= SEARCH_RESULTS {
            return Err(invalid());
        }
        let mut indices = Vec::new();
        for index in searches.split(',') {
            let index: usize = index.parse().map_err(|_| invalid())?;
            if index >= count || indices.contains(&index) {
                return Err(invalid());
            }
            indices.push(index);
        }
        Ok(SearchCursor {
            page,
            searches: indices,
        })
    }
}

pub(crate) fn search_has_more(total: u64, page: u64) -> bool {
    page * SEARCH_PAGE < total.min(SEARCH_RESULTS)
}

pub(crate) fn search_capped(search: &RepoSearch, total: u64) -> Option<String> {
    (total > SEARCH_RESULTS).then(|| {
        format!(
            "GitHub search lists at most the {SEARCH_RESULTS} most recently updated {}: \
             {SEARCH_CAP}={SEARCH_RESULTS}, asked for {total}",
            search.noun
        )
    })
}

pub(crate) fn search_args(
    search: &RepoSearch,
    repos: &[String],
    query: &InboxQuery,
    page: u64,
) -> Vec<String> {
    let mut terms = vec![
        if search.kind == WorkItemKind::Pr {
            "is:pr"
        } else {
            "is:issue"
        }
        .to_owned(),
    ];
    if query.state != StateFilter::All {
        terms.push("is:open".to_owned());
    }
    if search.assigned {
        terms.push("assignee:@me".to_owned());
    }
    if search.review_requested {
        terms.push("user-review-requested:@me".to_owned());
    }
    terms.extend(repos.iter().map(|repo| format!("repo:{repo}")));
    let text = query.search.trim();
    if !text.is_empty() {
        terms.push(text.to_owned());
    }
    [
        "api",
        "--hostname",
        "github.com",
        "--method",
        "GET",
        "search/issues",
        "-f",
    ]
    .into_iter()
    .map(str::to_owned)
    .chain(std::iter::once(format!("q={}", terms.join(" "))))
    .chain(
        (page > 1)
            .then(|| ["-f".to_owned(), format!("page={page}")])
            .into_iter()
            .flatten(),
    )
    .chain([
        "-f".to_owned(),
        format!("per_page={SEARCH_PAGE}"),
        "-f".to_owned(),
        "sort=updated".to_owned(),
        "-f".to_owned(),
        "order=desc".to_owned(),
    ])
    .collect()
}

#[derive(Deserialize)]
struct SearchAnswer {
    total_count: u64,
    items: Vec<SearchRow>,
}

#[derive(Deserialize)]
struct SearchRow {
    number: u64,
    title: String,
    html_url: String,
    state: String,
    #[serde(default)]
    state_reason: Option<String>,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    labels: Option<Vec<SourceLabel>>,
    #[serde(default)]
    assignees: Option<Vec<SourceAssignee>>,
    #[serde(default)]
    draft: Option<bool>,
    repository_url: String,
    #[serde(default)]
    pull_request: Option<SearchPull>,
    #[serde(default)]
    user: Option<SearchUser>,
}

#[derive(Deserialize)]
struct SearchUser {
    login: String,
    #[serde(rename = "type", default)]
    kind: Option<String>,
}

#[derive(Deserialize)]
struct SearchPull {
    #[serde(default)]
    merged_at: Option<String>,
}

pub(crate) fn parse_search(value: Value) -> Result<(Vec<InboxItem>, u64), BackendError> {
    let answer: SearchAnswer = serde_json::from_value(value)
        .map_err(|_| invalid("GitHub returned an invalid search answer"))?;
    let mut items = Vec::with_capacity(answer.items.len());
    for row in answer.items {
        let mut path = row.repository_url.trim_end_matches('/').rsplit('/');
        let name = path.next().unwrap_or("");
        let owner = path.next().unwrap_or("");
        let repo = repo_name(&format!("{owner}/{name}"))?;
        let kind = if row.pull_request.is_some() {
            WorkItemKind::Pr
        } else {
            WorkItemKind::Issue
        };
        let merged = row
            .pull_request
            .as_ref()
            .is_some_and(|pull| pull.merged_at.is_some());
        let assignees = row.assignees.unwrap_or_default();
        let author_bot = row
            .user
            .as_ref()
            .and_then(|user| user.kind.as_deref())
            .map(|kind| kind == "Bot");
        items.push(
            GithubWorkItem {
                kind,
                number: row.number,
                title: row.title,
                url: row.html_url,
                state: if merged {
                    "merged".to_owned()
                } else {
                    row.state.to_lowercase()
                },
                state_reason: row.state_reason.unwrap_or_default().to_lowercase(),
                created_at: row.created_at,
                updated_at: row.updated_at,
                labels: row
                    .labels
                    .unwrap_or_default()
                    .into_iter()
                    .map(|label| InboxLabel {
                        name: label.name,
                        color: label.color,
                    })
                    .collect(),
                assignees: assignees
                    .into_iter()
                    .map(|assignee| InboxAssignee {
                        avatar_url: avatar_url(&assignee.login),
                        login: assignee.login,
                    })
                    .collect(),
                draft: row.draft.unwrap_or(false),
                repo,
                author: row.user.map(|user| user.login),
                author_bot,
            }
            .to_item(""),
        );
    }
    Ok((items, answer.total_count))
}

pub(crate) fn notification_args(page: u32) -> Vec<String> {
    [
        "api",
        "--hostname",
        "github.com",
        "--method",
        "GET",
        "notifications",
        "-f",
    ]
    .into_iter()
    .map(str::to_owned)
    .chain([
        format!("per_page={NOTIFICATION_PAGE}"),
        "-f".to_owned(),
        format!("page={page}"),
    ])
    .collect()
}

pub(crate) fn mark_read_args(id: &str) -> Vec<String> {
    ["api", "--hostname", "github.com", "--method", "PATCH"]
        .into_iter()
        .map(str::to_owned)
        .chain(std::iter::once(format!("notifications/threads/{id}")))
        .collect()
}

pub(crate) fn valid_thread_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 20 && id.bytes().all(|byte| byte.is_ascii_digit())
}

#[derive(Deserialize)]
struct NotificationRow {
    id: String,
    unread: bool,
    #[serde(default)]
    updated_at: String,
    subject: NotificationSubject,
}

#[derive(Deserialize)]
struct NotificationSubject {
    #[serde(default)]
    url: Option<String>,
    #[serde(rename = "type")]
    kind: String,
}

pub(crate) fn parse_notifications(
    value: Value,
) -> Result<(Vec<UnreadThread>, usize), BackendError> {
    let rows: Vec<NotificationRow> = serde_json::from_value(value)
        .map_err(|_| invalid("GitHub returned an invalid notifications answer"))?;
    let count = rows.len();
    let mut threads = Vec::new();
    for row in rows {
        if !row.unread || !valid_thread_id(&row.id) {
            continue;
        }
        let expected = match row.subject.kind.as_str() {
            "PullRequest" => "pulls",
            "Issue" => "issues",
            _ => continue,
        };
        let Some(url) = row.subject.url else {
            continue;
        };
        let Some(path) = url.strip_prefix("https://api.github.com/repos/") else {
            continue;
        };
        let parts: Vec<&str> = path.split('/').collect();
        let [owner, name, segment, number] = parts.as_slice() else {
            continue;
        };
        let Ok(number) = number.parse::<u64>() else {
            continue;
        };
        if *segment != expected {
            continue;
        }
        let Ok(repo) = repo_name(&format!("{owner}/{name}")) else {
            continue;
        };
        threads.push(UnreadThread {
            repo,
            kind: if expected == "pulls" {
                WorkItemKind::Pr
            } else {
                WorkItemKind::Issue
            },
            number,
            id: row.id,
            updated_at: row.updated_at,
        });
    }
    Ok((threads, count))
}

pub(crate) fn parse_details(value: &Value) -> ItemDetails {
    let author = text(value, &["author", "login"]);
    ItemDetails {
        body: raw_text(value, &["body"]),
        author_avatar_url: avatar_url(&author),
        author,
        base_ref_name: text(value, &["baseRefName"]),
        head_ref_name: text(value, &["headRefName"]),
        review_decision: text(value, &["reviewDecision"]),
    }
}

fn raw_text(value: &Value, path: &[&str]) -> String {
    at(value, path)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

pub(crate) fn list_fields(kind: WorkItemKind) -> String {
    format!(
        "number,title,url,state,{}createdAt,updatedAt,labels,assignees{}",
        if kind == WorkItemKind::Issue {
            "stateReason,"
        } else {
            ""
        },
        if kind == WorkItemKind::Pr {
            ",isDraft"
        } else {
            ""
        }
    )
}

pub(crate) fn pr_action_args(
    repo: &str,
    number: u64,
    action: PrAction,
) -> Result<Vec<String>, BackendError> {
    if number == 0 {
        return Err(bad_input("GitHub pull request number must be positive"));
    }
    let repo = repo_name(repo)?;
    let (verb, flag) = match action {
        PrAction::Merge => ("merge", Some("--merge")),
        PrAction::Squash => ("merge", Some("--squash")),
        PrAction::Rebase => ("merge", Some("--rebase")),
        PrAction::Draft => ("ready", Some("--undo")),
        PrAction::Ready => ("ready", None),
        PrAction::Close => ("close", None),
        PrAction::Reopen => ("reopen", None),
        PrAction::Unknown => return Err(bad_input("Unknown GitHub pull request action")),
    };
    let mut args = vec![
        "pr".to_owned(),
        verb.to_owned(),
        number.to_string(),
        "--repo".to_owned(),
        repo,
    ];
    args.extend(flag.map(str::to_owned));
    Ok(args)
}

pub(crate) fn checks_args(repo: &str, number: u64) -> Result<Vec<String>, BackendError> {
    positive(number)?;
    Ok(vec![
        "pr".to_owned(),
        "view".to_owned(),
        number.to_string(),
        "--repo".to_owned(),
        repo_name(repo)?,
        "--json".to_owned(),
        "headRefOid,statusCheckRollup".to_owned(),
    ])
}

fn positive(number: u64) -> Result<(), BackendError> {
    if number == 0 || number > (1 << 53) - 1 {
        return Err(bad_input("GitHub pull request number must be positive"));
    }
    Ok(())
}

pub(crate) fn comment_input(
    kind: Option<WorkItemKind>,
    number: u64,
    body: &str,
) -> Result<(WorkItemKind, String), BackendError> {
    let kind = kind.filter(|kind| matches!(kind, WorkItemKind::Issue | WorkItemKind::Pr));
    let body = body.trim();
    match kind {
        Some(kind) if number > 0 && number < (1 << 53) && !body.is_empty() => {
            Ok((kind, body.to_owned()))
        }
        _ => Err(bad_input("Invalid GitHub comment input")),
    }
}

pub(crate) fn valid_node_id(value: &str) -> bool {
    let value = value.trim();
    !value.is_empty()
        && value.len() < 256
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'=' | b'-'))
}

pub(crate) fn url_from_output(output: &str) -> Result<String, BackendError> {
    output
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| line.starts_with("http://") || line.starts_with("https://"))
        .map(str::to_owned)
        .ok_or_else(|| invalid("GitHub did not return a comment URL"))
}

pub(crate) fn parse_reply(value: &Value) -> Result<String, BackendError> {
    let error = array(value, &["errors"])
        .first()
        .map(|first| text(first, &["message"]))
        .unwrap_or_default();
    if !error.is_empty() {
        return Err(invalid(error));
    }
    url_from_output(&text(
        value,
        &["data", "addPullRequestReviewThreadReply", "comment", "url"],
    ))
}

fn comment(node: &Value, kind: &str, path: &str, resolved: bool) -> Option<InboxComment> {
    if at(node, &["isMinimized"]) == Some(&Value::Bool(true)) {
        return None;
    }
    let author = text(node, &["author", "login"]);
    let created_at = text(node, &["createdAt"]);
    let id = text(node, &["id"]);
    let own_path = text(node, &["path"]);
    let line = if is_number(node, &["line"]) {
        Some(number(node, &["line"]))
    } else if is_number(node, &["originalLine"]) {
        Some(number(node, &["originalLine"]))
    } else {
        None
    };
    Some(InboxComment {
        id: if id.is_empty() {
            format!("{kind}:{author}:{created_at}")
        } else {
            id
        },
        kind: kind.to_owned(),
        author_avatar_url: avatar_url(&author),
        author,
        body: raw_text(node, &["body"]),
        created_at,
        url: text(node, &["url"]),
        state: String::new(),
        path: if own_path.is_empty() {
            path.to_owned()
        } else {
            own_path
        },
        line,
        resolved,
        thread_id: String::new(),
        replies: Vec::new(),
    })
}

pub(crate) fn parse_thread(value: &Value, kind: WorkItemKind) -> Result<InboxThread, BackendError> {
    let field = if kind == WorkItemKind::Pr {
        "pullRequest"
    } else {
        "issue"
    };
    let item = match at(value, &["data", "repository", field]) {
        Some(item) if truthy(item) => item,
        _ => {
            let message = array(value, &["errors"])
                .first()
                .map(|first| text(first, &["message"]))
                .unwrap_or_default();
            return Err(invalid(if message.is_empty() {
                "GitHub item not found".to_owned()
            } else {
                message
            }));
        }
    };
    let mut truncated = false;
    let mut nodes = |key: &str| -> Vec<Value> {
        let list = at(item, &[key]).cloned().unwrap_or(Value::Null);
        let nodes = array(&list, &["nodes"]).to_vec();
        if number(&list, &["totalCount"]) > i64::try_from(nodes.len()).unwrap_or(i64::MAX) {
            truncated = true;
        }
        nodes
    };
    let mut comments: Vec<InboxComment> = nodes("comments")
        .iter()
        .filter_map(|node| comment(node, "comment", "", false))
        .collect();
    let mut commits = Vec::new();
    if kind == WorkItemKind::Pr {
        for entry in nodes("commits") {
            let node = at(&entry, &["commit"]).cloned().unwrap_or(Value::Null);
            let oid = text(&node, &["oid"]);
            let committed_date = text(&node, &["committedDate"]);
            if oid.is_empty() || committed_date.is_empty() {
                continue;
            }
            let login = text(&node, &["author", "user", "login"]);
            commits.push(InboxCommit {
                oid,
                message_headline: text(&node, &["messageHeadline"]),
                author: if login.is_empty() {
                    text(&node, &["author", "name"])
                } else {
                    login
                },
                committed_date,
                url: text(&node, &["url"]),
            });
        }
        for node in nodes("reviews") {
            let state = text(&node, &["state"]).to_uppercase();
            let body = text(&node, &["body"]);
            let created_at = text(&node, &["submittedAt"]);
            if state.is_empty()
                || state == "PENDING"
                || (state == "COMMENTED" && body.is_empty())
                || created_at.is_empty()
            {
                continue;
            }
            let mut review = node.clone();
            if let Some(map) = review.as_object_mut() {
                map.insert("createdAt".to_owned(), Value::String(created_at));
            }
            if let Some(mapped) = comment(&review, "review", "", false) {
                comments.push(InboxComment { state, ..mapped });
            }
        }
        for node in nodes("reviewThreads") {
            if number(&node, &["comments", "totalCount"])
                > i64::try_from(array(&node, &["comments", "nodes"]).len()).unwrap_or(i64::MAX)
            {
                truncated = true;
            }
            let path = text(&node, &["path"]);
            let resolved = at(&node, &["isResolved"]) == Some(&Value::Bool(true));
            let thread_id = text(&node, &["id"]);
            let mut mapped = array(&node, &["comments", "nodes"])
                .iter()
                .filter_map(|entry| comment(entry, "review_comment", &path, resolved))
                .map(|item| InboxComment {
                    thread_id: thread_id.clone(),
                    ..item
                });
            if let Some(first) = mapped.next() {
                comments.push(InboxComment {
                    replies: mapped.collect(),
                    ..first
                });
            }
        }
    }
    comments.sort_by(|a, b| {
        locale_cmp(&a.created_at, &b.created_at).then_with(|| locale_cmp(&a.id, &b.id))
    });
    Ok(InboxThread {
        comments,
        truncated,
        review_decision: text(item, &["reviewDecision"]),
        base_ref_name: text(item, &["baseRefName"]),
        head_ref_name: text(item, &["headRefName"]),
        commits,
    })
}
