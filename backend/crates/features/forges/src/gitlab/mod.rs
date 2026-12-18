use async_trait::async_trait;
use serde_json::Value;

use super::config::{ForgeConfig, UrlConfig};
use super::forge::{
    ASSIGNED_TO_ME, CodeHost, EventWords, Forge, ForgeCaps, ForgeDescriptor, ForgeResult,
    HttpErrorRules, ItemLinks, WorkItemSource, refused, unsupported,
};
use super::git_remote::{ForgeGit, MAX_DIFF_BYTES};
use super::helpers::{
    array, at, blank_item, encode_component, is_number, normalize_project_path, number,
    plain_comment, rows, text,
};
use super::http::{Call, ProviderHttp, header, unconfirmed};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::http::SchemePolicy;
use minicode_protocol::ForgeId;
use minicode_protocol::automations::AutomationTriggerKind;
use minicode_protocol::inbox::{
    DiffFile, InboxAssignee, InboxConfigureParams, InboxDiff, InboxItem, InboxLabel, InboxThread,
    ItemDetails, ItemQuery, ItemRef, ItemScope, ProviderStatus, StateFilter, WorkItemKind,
};

pub(crate) const GITLAB: ForgeId = ForgeId::new("gitlab");

pub const DESCRIPTOR: ForgeDescriptor = ForgeDescriptor {
    id: GITLAB,
    label: "GitLab",
    short_label: "GitLab",
    caps: ForgeCaps {
        configure: true,
        diff: true,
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
        assigned_to_me: Some(ASSIGNED_TO_ME),
        pr_noun: "merge request",
    },
};

const DEFAULT_URL: &str = "https://gitlab.com";
const LIST_LIMIT: u32 = 40;
const PAGE: u32 = 100;

pub(crate) fn normalize_url(raw: &str) -> ForgeResult<String> {
    let raw = match raw.trim() {
        "" => DEFAULT_URL.to_owned(),
        trimmed if trimmed.contains("://") => trimmed.to_owned(),
        trimmed => format!("https://{trimmed}"),
    };
    if !raw.starts_with("http://") && !raw.starts_with("https://") {
        return Err(refused("GitLab URL must use HTTP or HTTPS"));
    }
    let invalid = || refused("GitLab URL is invalid");
    let rest = raw.split("://").nth(1).unwrap_or("");
    let dot = |part: &str| {
        matches!(
            part.to_lowercase().as_str(),
            "." | ".." | "%2e" | "%2e%2e" | "%2e." | ".%2e"
        )
    };
    if rest.is_empty()
        || rest.starts_with('/')
        || rest.contains(['@', '?', '#', '\\'])
        || rest.contains(char::is_whitespace)
        || rest.split('/').skip(1).any(dot)
    {
        return Err(invalid());
    }
    let trimmed = raw.trim_end_matches('/');
    let trimmed = trimmed.strip_suffix("/api/v4").unwrap_or(trimmed);
    let url = url::Url::parse(trimmed.trim_end_matches('/')).map_err(|_| invalid())?;
    Ok(format!(
        "{}{}",
        url.origin().ascii_serialization(),
        url.path().trim_end_matches('/')
    ))
}

pub(crate) fn valid_project_path(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    parts.len() >= 2
        && parts.iter().all(|part| {
            !part.is_empty()
                && *part != "."
                && *part != ".."
                && !part.contains(['?', '#', '\\'])
                && !part.contains(char::is_whitespace)
        })
}

fn validate_repo(repo: &str) -> ForgeResult<String> {
    let repo = repo.trim();
    if !valid_project_path(repo) {
        return Err(refused("Invalid GitLab project"));
    }
    Ok(repo.to_owned())
}

pub(crate) fn project_from_remote(remote: &str, configured: &str) -> Option<String> {
    let config = url::Url::parse(&normalize_url(configured).ok()?).ok()?;
    let host = config.host_str()?.to_lowercase();
    let remote = remote.trim();
    let (authority, path) = if remote.contains("://") {
        let (scheme, rest) = remote.split_once("://")?;
        if scheme.is_empty()
            || !scheme
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            return None;
        }
        let (authority, path) = rest.split_once('/')?;
        if authority.is_empty() || path.is_empty() {
            return None;
        }
        (authority, path)
    } else {
        let (authority, path) = remote.split_once(':')?;
        if authority.is_empty() || path.is_empty() {
            return None;
        }
        (authority, path)
    };
    let authority = authority.rsplit('@').next().unwrap_or("").to_lowercase();
    let authority = match authority.rsplit_once(':') {
        Some((name, port))
            if !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            name.to_owned()
        }
        _ => authority,
    };
    if authority != host {
        return None;
    }
    let mut path = path.trim_matches('/').to_owned();
    let prefix = config.path().trim_matches('/');
    if !prefix.is_empty() {
        path = path.strip_prefix(&format!("{prefix}/"))?.to_owned();
    }
    let path = path.strip_suffix(".git").unwrap_or(&path).to_owned();
    valid_project_path(&path).then_some(path)
}

pub(crate) fn gitlab_bot(username: &str, bot: Option<bool>) -> bool {
    if bot == Some(true) {
        return true;
    }
    let username = username.to_lowercase();
    ["project_", "group_"].iter().any(|prefix| {
        username.strip_prefix(prefix).is_some_and(|rest| {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            digits > 0 && rest[digits..].starts_with("_bot")
        })
    })
}

pub(crate) fn parse_work_item(row: &Value, kind: WorkItemKind, repo: &str) -> Option<InboxItem> {
    if !matches!(kind, WorkItemKind::Issue | WorkItemKind::Pr) {
        return None;
    }
    let item_number = u64::try_from(number(row, &["iid"]))
        .ok()
        .filter(|n| *n > 0)?;
    let title = text(row, &["title"]);
    let state = text(row, &["state"]).to_lowercase();
    let mut people: Vec<&Value> = array(row, &["assignees"]).iter().collect();
    if people.is_empty() && at(row, &["assignee"]).is_some_and(super::helpers::truthy) {
        people.extend(at(row, &["assignee"]));
    }
    let lower = title.to_lowercase();
    let author = at(row, &["author", "username"])
        .and_then(Value::as_str)
        .filter(|username| !username.is_empty());
    let bot = at(row, &["author", "bot"]).and_then(Value::as_bool);
    Some(InboxItem {
        number: item_number,
        url: text(row, &["web_url"]),
        state: if matches!(state.as_str(), "opened" | "reopened") {
            "open".to_owned()
        } else {
            state
        },
        updated_at: text(row, &["updated_at"]),
        created_at: Some(text(row, &["created_at"])),
        labels: array(row, &["labels"])
            .iter()
            .map(|label| match label {
                Value::String(name) => InboxLabel {
                    name: name.trim().to_owned(),
                    color: String::new(),
                },
                _ => InboxLabel {
                    name: text(label, &["name"]),
                    color: text(label, &["color"]).trim_start_matches('#').to_owned(),
                },
            })
            .filter(|label| !label.name.is_empty())
            .collect(),
        assignees: people
            .into_iter()
            .map(|person| {
                let username = text(person, &["username"]);
                InboxAssignee {
                    login: if username.is_empty() {
                        text(person, &["name"])
                    } else {
                        username
                    },
                    avatar_url: text(person, &["avatar_url"]),
                }
            })
            .filter(|person| !person.login.is_empty())
            .collect(),
        draft: kind == WorkItemKind::Pr
            && (at(row, &["draft"]) == Some(&Value::Bool(true))
                || at(row, &["work_in_progress"]) == Some(&Value::Bool(true))
                || lower.starts_with("draft:")
                || lower.starts_with("wip:")),
        title,
        repo: repo.to_owned(),
        attention_reason: Some(String::new()),
        author: author.map(str::to_owned),
        author_bot: author.map(|username| gitlab_bot(username, bot)),
        ..blank_item(GITLAB, kind.into())
    })
}

pub(crate) fn parse_work_items(
    value: &Value,
    kind: WorkItemKind,
    repo: &str,
) -> ForgeResult<Vec<InboxItem>> {
    Ok(rows(value, &[], "GitLab did not return work items")?
        .iter()
        .filter_map(|row| parse_work_item(row, kind, repo))
        .collect())
}

pub(crate) fn parse_todos(value: &Value, kind: WorkItemKind) -> ForgeResult<Vec<InboxItem>> {
    Ok(rows(value, &[], "GitLab did not return to-do items")?
        .iter()
        .filter_map(|row| {
            let repo = text(row, &["project", "path_with_namespace"]);
            if !valid_project_path(&repo) {
                return None;
            }
            let mut item =
                parse_work_item(at(row, &["target"]).unwrap_or(&Value::Null), kind, &repo)?;
            if item.url.is_empty() {
                item.url = text(row, &["target_url"]);
            }
            if item.updated_at.is_empty() {
                item.updated_at = text(row, &["created_at"]);
            }
            item.attention_reason = Some(text(row, &["action_name"]));
            Some(item)
        })
        .collect())
}

pub(crate) fn parse_details(value: &Value, kind: WorkItemKind) -> ForgeResult<ItemDetails> {
    if !value.is_object() {
        return Err(
            BackendError::new(ErrorCode::Unavailable, "GitLab did not return that item").into(),
        );
    }
    let username = text(value, &["author", "username"]);
    let pr = kind == WorkItemKind::Pr;
    Ok(ItemDetails {
        body: text(value, &["description"]),
        author: if username.is_empty() {
            text(value, &["author", "name"])
        } else {
            username
        },
        author_avatar_url: text(value, &["author", "avatar_url"]),
        base_ref_name: if pr {
            text(value, &["target_branch"])
        } else {
            String::new()
        },
        head_ref_name: if pr {
            text(value, &["source_branch"])
        } else {
            String::new()
        },
        review_decision: String::new(),
    })
}

fn note_url(base: &str, repo: &str, kind: WorkItemKind, item: u64, id: i64) -> String {
    let collection = if kind == WorkItemKind::Pr {
        "merge_requests"
    } else {
        "issues"
    };
    format!("{base}/{repo}/-/{collection}/{item}#note_{id}")
}

pub(crate) fn parse_thread(
    value: &Value,
    base: &str,
    repo: &str,
    kind: WorkItemKind,
    item: u64,
    truncated: bool,
) -> ForgeResult<InboxThread> {
    let mut comments: Vec<_> = rows(value, &[], "GitLab did not return comments")?
        .iter()
        .filter(|row| at(row, &["system"]) != Some(&Value::Bool(true)) && is_number(row, &["id"]))
        .map(|row| {
            let id = number(row, &["id"]);
            let username = text(row, &["author", "username"]);
            let mut comment = plain_comment(
                id.to_string(),
                if username.is_empty() {
                    text(row, &["author", "name"])
                } else {
                    username
                },
                text(row, &["author", "avatar_url"]),
                text(row, &["body"]),
                text(row, &["created_at"]),
                note_url(base, repo, kind, item, id),
            );
            comment.resolved = at(row, &["resolved"]) == Some(&Value::Bool(true));
            comment
        })
        .collect();
    comments.reverse();
    Ok(InboxThread {
        comments,
        truncated,
        ..InboxThread::default()
    })
}

pub(crate) fn diff_counts(diff: &str) -> (i64, i64) {
    let mut counts = (0, 0);
    for line in diff.split('\n') {
        if line.starts_with('+') && !line.starts_with("+++") {
            counts.0 += 1;
        } else if line.starts_with('-') && !line.starts_with("---") {
            counts.1 += 1;
        }
    }
    counts
}

pub(crate) fn parse_diff(value: &Value, has_next: bool) -> ForgeResult<InboxDiff> {
    let mut result = InboxDiff {
        truncated: has_next,
        ..InboxDiff::default()
    };
    for row in rows(value, &[], "GitLab did not return merge request diffs")? {
        let old_path = text(row, &["old_path"]);
        let new_path = if at(row, &["new_path"]).is_some_and(Value::is_string) {
            text(row, &["new_path"])
        } else {
            old_path.clone()
        };
        if old_path.is_empty() && new_path.is_empty() {
            continue;
        }
        let diff = at(row, &["diff"]).and_then(Value::as_str).unwrap_or("");
        let (additions, deletions) = diff_counts(diff);
        result.additions += additions;
        result.deletions += deletions;
        result.files.push(DiffFile {
            path: if new_path.is_empty() {
                old_path.clone()
            } else {
                new_path.clone()
            },
            additions,
            deletions,
        });
        let flag = |key: &str| at(row, &[key]) == Some(&Value::Bool(true));
        result.truncated |= flag("too_large") || flag("collapsed");
        if diff.is_empty() {
            continue;
        }
        let old = if old_path.is_empty() {
            &new_path
        } else {
            &old_path
        };
        let next = if new_path.is_empty() {
            &old_path
        } else {
            &new_path
        };
        let mut block = format!("diff --git a/{old} b/{next}\n");
        if flag("new_file") {
            block.push_str("new file mode 100644\n");
        }
        if flag("deleted_file") {
            block.push_str("deleted file mode 100644\n");
        }
        if flag("renamed_file") {
            block.push_str(&format!("rename from {old}\nrename to {next}\n"));
        }
        let from = if flag("new_file") {
            "/dev/null".to_owned()
        } else {
            format!("a/{old}")
        };
        let to = if flag("deleted_file") {
            "/dev/null".to_owned()
        } else {
            format!("b/{next}")
        };
        block.push_str(&format!(
            "--- {from}\n+++ {to}\n{diff}{}",
            if diff.ends_with('\n') { "" } else { "\n" }
        ));
        if result.patch.len() + block.len() > MAX_DIFF_BYTES {
            result.truncated = true;
        } else {
            result.patch.push_str(&block);
        }
    }
    Ok(result)
}

fn item_ref(item: &ItemRef) -> ForgeResult<(String, WorkItemKind, u64)> {
    let repo = validate_repo(item.repo.as_deref().unwrap_or(""))?;
    match (item.kind, item.number) {
        (Some(kind @ (WorkItemKind::Issue | WorkItemKind::Pr)), Some(number)) if number > 0 => {
            Ok((repo, kind, number))
        }
        _ => Err(refused(
            "a GitLab item needs its repo, kind (issue or pr) and a positive number",
        )),
    }
}

fn item_path(repo: &str, kind: WorkItemKind, item: u64) -> String {
    let collection = if kind == WorkItemKind::Pr {
        "merge_requests"
    } else {
        "issues"
    };
    format!("/projects/{}/{collection}/{item}", encode_component(repo))
}

fn list_kind(query: &ItemQuery) -> ForgeResult<WorkItemKind> {
    match query.kind {
        Some(kind @ (WorkItemKind::Issue | WorkItemKind::Pr)) => Ok(kind),
        _ => Err(refused("a GitLab list needs its kind: issue or pr")),
    }
}

pub struct GitlabSource {
    config: ForgeConfig,
    http: ProviderHttp,
    git: ForgeGit,
}

impl GitlabSource {
    pub fn new(config: ForgeConfig, http: ProviderHttp, git: ForgeGit) -> GitlabSource {
        GitlabSource { config, http, git }
    }

    async fn configuration(&self) -> ForgeResult<Option<UrlConfig>> {
        let stored = self.config.blocking(|config| config.read()).await?;
        match stored {
            Some(stored) if !stored.token.trim().is_empty() => Ok(Some(UrlConfig {
                version: stored.version,
                url: normalize_url(&stored.url)?,
                token: stored.token.trim().to_owned(),
            })),
            _ => Ok(None),
        }
    }

    async fn require(&self) -> ForgeResult<UrlConfig> {
        self.configuration().await?.ok_or_else(|| {
            BackendError::new(ErrorCode::Unavailable, "Connect GitLab in Settings").into()
        })
    }

    async fn api(
        &self,
        config: &UrlConfig,
        path: &str,
        form: Option<String>,
        mutation: bool,
    ) -> ForgeResult<super::http::Answer> {
        self.api_with(self, config, path, form, mutation).await
    }

    async fn api_with(
        &self,
        rules: &dyn HttpErrorRules,
        config: &UrlConfig,
        path: &str,
        form: Option<String>,
        mutation: bool,
    ) -> ForgeResult<super::http::Answer> {
        let url = format!("{}/api/v4{path}", config.url);
        let mut headers = vec![("PRIVATE-TOKEN", config.token.as_str())];
        if form.is_some() {
            headers.push(("Content-Type", "application/x-www-form-urlencoded"));
        }
        let body = form.map(Value::String);
        self.http
            .request(Call {
                rules,
                url: &url,
                headers: &headers,
                body: body.as_ref(),
                mutation,
                scheme: SchemePolicy::HttpOrHttps,
            })
            .await
    }
}

#[async_trait]
impl WorkItemSource for GitlabSource {
    async fn status(&self) -> ForgeResult<ProviderStatus> {
        let config = self.configuration().await?;
        Ok(ProviderStatus {
            connected: config.is_some(),
            url: Some(config.map_or_else(|| DEFAULT_URL.to_owned(), |config| config.url)),
            ..ProviderStatus::default()
        })
    }

    async fn configure(&self, input: &InboxConfigureParams) -> ForgeResult<ProviderStatus> {
        let url = normalize_url(input.url.as_deref().unwrap_or(""))?;
        let token = input.token.trim().to_owned();
        if token.is_empty() {
            self.config.blocking(|config| config.delete()).await?;
            return Ok(ProviderStatus {
                connected: false,
                url: Some(url),
                ..ProviderStatus::default()
            });
        }
        let candidate = UrlConfig {
            version: 1,
            url: url.clone(),
            token,
        };
        let user = self.api(&candidate, "/user", None, false).await?;
        if !is_number(&user.value, &["id"]) {
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                "GitLab did not return the current user",
            )
            .into());
        }
        self.config
            .blocking(move |config| config.write(&candidate))
            .await?;
        Ok(ProviderStatus {
            connected: true,
            url: Some(url),
            ..ProviderStatus::default()
        })
    }

    async fn repositories(&self, cwd: &str) -> ForgeResult<Vec<String>> {
        let config = self.require().await?;
        let repo = self
            .git
            .repository_for(cwd, DESCRIPTOR.label, |remote| {
                project_from_remote(remote, &config.url)
            })
            .await?;
        Ok(vec![repo])
    }

    async fn items(&self, scope: &ItemScope, query: &ItemQuery) -> ForgeResult<Vec<InboxItem>> {
        let kind = list_kind(query)?;
        let limit = query.limit.unwrap_or(LIST_LIMIT);
        let config = self.require().await?;
        match scope {
            ItemScope::Repository { cwd, repo } => {
                let repo = validate_repo(repo)?;
                let path = format!(
                    "/projects/{}/{}?state={}&order_by=updated_at&sort=desc&per_page={limit}&with_labels_details=true&scope={}",
                    encode_component(&repo),
                    if kind == WorkItemKind::Pr {
                        "merge_requests"
                    } else {
                        "issues"
                    },
                    if query.state == StateFilter::All {
                        "all"
                    } else {
                        "opened"
                    },
                    if query.assigned_to_me {
                        "assigned_to_me"
                    } else {
                        "all"
                    }
                );
                let answer = self.api(&config, &path, None, false).await?;
                let project = normalize_project_path(cwd);
                Ok(parse_work_items(&answer.value, kind, &repo)?
                    .into_iter()
                    .map(|item| InboxItem {
                        project_path: project.clone(),
                        ..item
                    })
                    .collect())
            }
            ItemScope::Todos => {
                let path = format!(
                    "/todos?state=pending&type={}&per_page={limit}",
                    if kind == WorkItemKind::Pr {
                        "MergeRequest"
                    } else {
                        "Issue"
                    }
                );
                let answer = self.api(&config, &path, None, false).await?;
                parse_todos(&answer.value, kind)
            }
            _ => Err(unsupported(DESCRIPTOR.label, "this item scope")),
        }
    }

    async fn details(&self, item: &ItemRef) -> ForgeResult<ItemDetails> {
        let config = self.require().await?;
        let (repo, kind, number) = item_ref(item)?;
        let answer = self
            .api(&config, &item_path(&repo, kind, number), None, false)
            .await?;
        parse_details(&answer.value, kind)
    }

    async fn thread(&self, item: &ItemRef) -> ForgeResult<InboxThread> {
        let config = self.require().await?;
        let (repo, kind, number) = item_ref(item)?;
        let path = format!(
            "{}/notes?order_by=created_at&sort=desc&per_page={PAGE}",
            item_path(&repo, kind, number)
        );
        let answer = self.api(&config, &path, None, false).await?;
        parse_thread(
            &answer.value,
            &config.url,
            &repo,
            kind,
            number,
            answer.has_header("X-Next-Page"),
        )
    }

    async fn comment(
        &self,
        item: &ItemRef,
        body: &str,
        reply_to: Option<&str>,
    ) -> ForgeResult<String> {
        self.check_comment(item, body, reply_to)?;
        let config = self.require().await?;
        let (repo, kind, number) = item_ref(item)?;
        let form = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("body", body.trim())
            .finish();
        let answer = self
            .api(
                &config,
                &format!("{}/notes", item_path(&repo, kind, number)),
                Some(form),
                true,
            )
            .await?;
        if !is_number(&answer.value, &["id"]) {
            return Err(unconfirmed("GitLab did not return a comment"));
        }
        Ok(note_url(
            &config.url,
            &repo,
            kind,
            number,
            super::helpers::number(&answer.value, &["id"]),
        ))
    }

    fn check_comment(&self, item: &ItemRef, body: &str, reply_to: Option<&str>) -> ForgeResult<()> {
        item_ref(item)?;
        if body.trim().is_empty() {
            return Err(refused("Comment cannot be empty"));
        }
        if reply_to.is_some_and(|reply| !reply.trim().is_empty()) {
            return Err(unsupported(DESCRIPTOR.label, "replies"));
        }
        Ok(())
    }

    async fn diff(&self, item: &ItemRef, _full_context: bool) -> ForgeResult<InboxDiff> {
        let config = self.require().await?;
        let repo = validate_repo(item.repo.as_deref().unwrap_or(""))?;
        let number = item
            .number
            .filter(|number| *number > 0)
            .ok_or_else(|| refused("a GitLab merge request needs a positive number"))?;
        let item = item_path(&repo, WorkItemKind::Pr, number);
        let path = format!("{item}/diffs?per_page={PAGE}");
        match self
            .api_with(&DiffsRules(self), &config, &path, None, false)
            .await
        {
            Ok(answer) => parse_diff(&answer.value, answer.has_header("X-Next-Page")),
            Err(failure) if failure.error().code == ErrorCode::NotFound => {
                let answer = self
                    .api(&config, &format!("{item}/changes"), None, false)
                    .await?;
                let overflow = at(&answer.value, &["overflow"]) == Some(&Value::Bool(true));
                parse_diff(
                    at(&answer.value, &["changes"]).unwrap_or(&Value::Null),
                    answer.has_header("X-Next-Page") || overflow,
                )
            }
            Err(failure) => Err(failure),
        }
    }
}

impl Forge for GitlabSource {
    fn descriptor(&self) -> &ForgeDescriptor {
        &DESCRIPTOR
    }

    fn tracker(&self) -> Option<&dyn WorkItemSource> {
        Some(self)
    }

    fn code_host(&self) -> Option<&dyn CodeHost> {
        None
    }

    fn links(&self) -> Option<&dyn ItemLinks> {
        None
    }
}

impl HttpErrorRules for GitlabSource {
    fn label(&self) -> &'static str {
        DESCRIPTOR.label
    }

    fn credentials_message(&self) -> &'static str {
        "GitLab access token is invalid"
    }

    fn credentials_refused(&self, status: u16) -> bool {
        status == 401
    }

    fn resource_refused(&self, status: u16) -> bool {
        status == 403
    }

    fn reset_at(&self, headers: &[(String, String)]) -> Option<i64> {
        let seconds: i64 = header(headers, "ratelimit-reset")?.trim().parse().ok()?;
        seconds.checked_mul(1000)
    }
}

struct DiffsRules<'a>(&'a GitlabSource);

impl HttpErrorRules for DiffsRules<'_> {
    fn label(&self) -> &'static str {
        self.0.label()
    }

    fn limited_in_body(&self, value: &Value) -> Option<String> {
        self.0.limited_in_body(value)
    }

    fn reset_at(&self, headers: &[(String, String)]) -> Option<i64> {
        self.0.reset_at(headers)
    }

    fn failed_status(&self, status: u16) -> bool {
        self.0.failed_status(status)
    }

    fn credentials_refused(&self, status: u16) -> bool {
        self.0.credentials_refused(status)
    }

    fn resource_refused(&self, status: u16) -> bool {
        self.0.resource_refused(status)
    }

    fn credentials_message(&self) -> &'static str {
        self.0.credentials_message()
    }

    fn not_found(&self, status: u16) -> Option<&'static str> {
        (status == 404).then_some("GitLab has no merge request diffs here")
    }

    fn message(&self, value: &Value) -> String {
        self.0.message(value)
    }

    fn fallback_message(&self, status: u16) -> Option<&'static str> {
        self.0.fallback_message(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(author: Value) -> InboxItem {
        let row = json!({ "iid": 1, "title": "T", "state": "opened", "author": author });
        parse_work_item(&row, WorkItemKind::Pr, "group/project").unwrap()
    }

    #[test]
    fn a_row_says_its_author_and_whether_a_bot_wrote_it() {
        let person = row(json!({ "username": "alice", "bot": false }));
        assert_eq!(person.author.as_deref(), Some("alice"));
        assert_eq!(person.author_bot, Some(false));
        let flagged = row(json!({ "username": "helper", "bot": true }));
        assert_eq!(flagged.author_bot, Some(true));
        let unknown = row(Value::Null);
        assert_eq!(unknown.author, None);
        assert_eq!(unknown.author_bot, None);
    }

    #[test]
    fn a_bot_author_is_told_by_its_flag_or_token_name() {
        assert!(gitlab_bot("project_12_bot_abc", None));
        assert!(gitlab_bot("group_3_bot", None));
        assert!(gitlab_bot("someone", Some(true)));
        assert!(!gitlab_bot("robot", None));
        assert!(!gitlab_bot("project_bot", None));
        assert!(!gitlab_bot("project_12_robot", Some(false)));
    }
}
