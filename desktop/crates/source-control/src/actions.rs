use gpui::AsyncApp;
use minicode_app_client::rules::git_rules::text::{
    PrPromptInput, build_pr_content_prompt, parse_pr_content,
};
use minicode_app_client::rules::git_rules::working_tree::DiffSide;
use minicode_connection::link::CommandError;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::git::{
    GitChangedFile, GitCwdParams, GitDiffIndex, GitDiscardAllMethod, GitDiscardFileMethod,
    GitFileParams, GitFileStatus, GitPr, GitRangeContext, GitStageAllMethod, GitStageFileMethod,
    GitUnstageAllMethod, GitUnstageFileMethod,
};
use minicode_connection::minicode_protocol::text_runs::{
    TextCancel, TextRun, TextRunParams, TextRunRef, TextRunStatus, TextRunTimeout, TextRunTopic,
};

use minicode_app_core::machine::Machine;

pub const PUSHED_AMEND: &str = "Amend a commit that is already pushed? Minicode cannot push the result. You will need a force push from the terminal.";
pub const NO_PROJECT: &str = "No project folder";
pub const LOADING_CHANGES: &str = "Loading changes…";
pub const NO_CHANGES: &str = "No uncommitted changes";
pub const PULL_DONE: &str = "Pull complete";
pub const NO_PR_CONTENT: &str = "Could not prepare pull request content";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChangesView {
    #[default]
    List,
    Tree,
}

pub const CHANGES_VIEW_SETTING: &str = "monocode.changesView";

impl ChangesView {
    pub fn parse(stored: Option<&str>) -> Self {
        match stored {
            Some("tree") => ChangesView::Tree,
            _ => ChangesView::List,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ChangesView::List => "list",
            ChangesView::Tree => "tree",
        }
    }

    pub fn toggled(self) -> Self {
        match self {
            ChangesView::List => ChangesView::Tree,
            ChangesView::Tree => ChangesView::List,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileAction {
    Stage,
    Unstage,
    Discard,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub message: String,
    pub ok: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitCall {
    StageFile(String),
    UnstageFile(String),
    DiscardFile(String),
    StageAll,
    UnstageAll,
    DiscardAll,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planned {
    pub ask: Option<Question>,
    pub busy: String,
    pub call: GitCall,
    pub rewritten: Rewritten,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Rewritten {
    #[default]
    Nothing,
    Files(Vec<String>),
    All,
}

pub fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub fn dirname(relative: &str) -> &str {
    match relative.rfind('/') {
        Some(at) if at > 0 => &relative[..at],
        _ => "",
    }
}

fn discard_question(file: &GitChangedFile) -> Question {
    let name = basename(&file.relative);
    if file.status == GitFileStatus::Untracked {
        Question {
            message: format!("Delete untracked file {name}?"),
            ok: "Delete",
        }
    } else {
        Question {
            message: format!("Discard changes in {name}? This cannot be undone."),
            ok: "Discard",
        }
    }
}

pub fn plan_file(file: &GitChangedFile, action: FileAction) -> Planned {
    let relative = file.relative.clone();
    let (ask, call, rewritten) = match action {
        FileAction::Stage => (
            None,
            GitCall::StageFile(relative.clone()),
            Rewritten::Nothing,
        ),
        FileAction::Unstage => (
            None,
            GitCall::UnstageFile(relative.clone()),
            Rewritten::Nothing,
        ),
        FileAction::Discard => (
            Some(discard_question(file)),
            GitCall::DiscardFile(relative.clone()),
            Rewritten::Files(vec![file.path.clone()]),
        ),
    };
    Planned {
        ask,
        busy: relative,
        call,
        rewritten,
    }
}

pub fn plan_all(
    action: FileAction,
    unstaged: &[GitChangedFile],
    unstaged_total: u64,
) -> Option<Planned> {
    let (key, call) = match action {
        FileAction::Stage => ("stage", GitCall::StageAll),
        FileAction::Unstage => ("unstage", GitCall::UnstageAll),
        FileAction::Discard => ("discard", GitCall::DiscardAll),
    };
    let mut planned = Planned {
        ask: None,
        busy: key.into(),
        call,
        rewritten: Rewritten::Nothing,
    };
    if action != FileAction::Discard {
        return Some(planned);
    }
    if unstaged_total == 0 {
        return None;
    }
    let only = unstaged.first().filter(|_| unstaged_total == 1);
    planned.ask = Some(match only {
        Some(file) => discard_question(file),
        None => Question {
            message: format!(
                "Discard all unstaged changes in {unstaged_total} files? This cannot be undone."
            ),
            ok: "Discard",
        },
    });
    planned.rewritten = Rewritten::Files(unstaged.iter().map(|file| file.path.clone()).collect());
    Some(planned)
}

pub async fn run_call(
    machine: &Machine,
    cwd: &str,
    call: &GitCall,
    cx: &mut AsyncApp,
) -> Result<(), CommandError> {
    let file = |relative: &String| GitFileParams {
        cwd: cwd.to_owned(),
        relative: relative.clone(),
    };
    let whole = || GitCwdParams {
        cwd: cwd.to_owned(),
    };
    let request = cx.update(|cx| match call {
        GitCall::StageFile(relative) => machine.request::<GitStageFileMethod>(file(relative), cx),
        GitCall::UnstageFile(relative) => {
            machine.request::<GitUnstageFileMethod>(file(relative), cx)
        }
        GitCall::DiscardFile(relative) => {
            machine.request::<GitDiscardFileMethod>(file(relative), cx)
        }
        GitCall::StageAll => machine.request::<GitStageAllMethod>(whole(), cx),
        GitCall::UnstageAll => machine.request::<GitUnstageAllMethod>(whole(), cx),
        GitCall::DiscardAll => machine.request::<GitDiscardAllMethod>(whole(), cx),
    });
    request.await.map(drop)
}

fn trim_js(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

pub struct Gate<'a> {
    pub index: Option<&'a GitDiffIndex>,
    pub pr: Option<&'a GitPr>,
    pub busy: bool,
    pub amend: bool,
    pub message: &'a str,
    pub remote: bool,
}

impl Gate<'_> {
    fn has_remote(&self) -> bool {
        self.index.is_some_and(|index| index.sync.remote.is_some())
    }

    pub fn has_open_pr(&self) -> bool {
        self.pr.is_some_and(|pr| pr.state == "open")
    }

    pub fn diverged(&self) -> bool {
        self.index
            .is_some_and(|index| index.sync.ahead > 0 && index.sync.behind > 0)
    }

    pub fn on_default(&self) -> bool {
        self.index.is_some_and(|index| {
            index.branch.is_some()
                && index.sync.default_branch.is_some()
                && index.branch == index.sync.default_branch
        })
    }

    fn files(&self) -> &[GitChangedFile] {
        self.index.map_or(&[], |index| &index.files)
    }

    pub fn can_generate(&self) -> bool {
        !self.files().is_empty() && !self.busy && !self.remote
    }

    pub fn can_commit(&self) -> bool {
        (self.files().iter().any(|file| file.staged) || self.amend)
            && !trim_js(self.message).is_empty()
            && !self.busy
    }

    pub fn can_create_pr(&self) -> bool {
        let Some(index) = self.index else {
            return false;
        };
        self.has_remote()
            && index.branch.is_some()
            && index.sync.default_branch.is_some()
            && !self.has_open_pr()
            && !self.on_default()
            && !self.diverged()
            && index.files.is_empty()
            && index.sync.ahead_of_default > 0
            && index.sync.behind == 0
    }

    pub fn can_view_pr(&self) -> bool {
        self.has_open_pr() && self.pr.is_some_and(|pr| !pr.url.is_empty())
    }

    pub fn can_publish(&self) -> bool {
        self.has_remote()
            && self
                .index
                .is_some_and(|index| index.sync.upstream.is_none())
    }

    pub fn can_sync(&self) -> bool {
        self.has_remote()
            && self.index.is_some_and(|index| {
                index.sync.upstream.is_some() && (index.sync.ahead > 0 || index.sync.behind > 0)
            })
    }

    pub fn can_pull(&self) -> bool {
        self.index
            .is_some_and(|index| index.sync.remote.is_some() && index.sync.upstream.is_some())
    }

    pub fn can_commit_push(&self) -> bool {
        self.can_commit()
            && self.has_remote()
            && !self.diverged()
            && (!self.amend || !self.index.is_some_and(|index| index.sync.head_pushed))
    }

    pub fn can_commit_push_pr(&self) -> bool {
        self.can_commit_push() && !self.has_open_pr() && !self.on_default()
    }

    pub fn can_open_menu(&self) -> bool {
        self.index.is_some_and(|index| index.branch.is_some()) && !self.busy
    }

    pub fn shows_sync_actions(&self) -> bool {
        self.has_remote()
            && (self.can_publish()
                || self.can_sync()
                || self.shows_create_pr()
                || self.has_open_pr())
    }

    pub fn shows_create_pr(&self) -> bool {
        !self.has_open_pr() && !self.on_default()
    }

    pub fn default_branch_question(&self, pr: bool) -> Option<Question> {
        let branch = self.index.and_then(|index| index.branch.as_deref())?;
        self.on_default().then(|| Question {
            message: if pr {
                format!("Create a pull request from default branch \"{branch}\"?")
            } else {
                format!("Push to default branch \"{branch}\"?")
            },
            ok: "OK",
        })
    }

    pub fn amend_question(&self) -> Option<Question> {
        (self.amend && self.index.is_some_and(|index| index.sync.head_pushed)).then(|| Question {
            message: PUSHED_AMEND.into(),
            ok: "Amend",
        })
    }
}

fn plural(count: u64) -> &'static str {
    if count == 1 { "" } else { "s" }
}

pub fn sync_status_label(index: &GitDiffIndex) -> String {
    let sync = &index.sync;
    if sync.ahead > 0 && sync.behind > 0 {
        format!(
            "Diverged from {}",
            sync.upstream.as_deref().unwrap_or("upstream")
        )
    } else if sync.ahead > 0 {
        format!("{} unpushed commit{}", sync.ahead, plural(sync.ahead))
    } else if sync.behind > 0 {
        format!("{} incoming commit{}", sync.behind, plural(sync.behind))
    } else {
        "No files".into()
    }
}

pub fn empty_label(index: Option<&GitDiffIndex>) -> String {
    match index {
        None => LOADING_CHANGES.into(),
        Some(index) if index.sync.ahead > 0 || index.sync.behind > 0 => sync_status_label(index),
        Some(_) => NO_CHANGES.into(),
    }
}

pub fn sync_title(index: &GitDiffIndex, syncing: bool, can_publish: bool) -> String {
    let sync = &index.sync;
    let dest = sync.upstream.clone().unwrap_or_else(|| {
        format!(
            "{}/{}",
            sync.remote.as_deref().unwrap_or("origin"),
            index.branch.as_deref().unwrap_or("HEAD")
        )
    });
    if syncing {
        "Synchronizing changes...".into()
    } else if can_publish {
        match &index.branch {
            Some(branch) => format!("Publish branch \"{branch}\""),
            None => "Publish branch".into(),
        }
    } else if sync.behind > 0 && sync.ahead > 0 {
        format!(
            "Pull {} commit{} from {dest} and push {} commit{} to it",
            sync.behind,
            plural(sync.behind),
            sync.ahead,
            plural(sync.ahead)
        )
    } else if sync.behind > 0 {
        format!(
            "Pull {} commit{} from {dest}",
            sync.behind,
            plural(sync.behind)
        )
    } else {
        format!("Push {} commit{} to {dest}", sync.ahead, plural(sync.ahead))
    }
}

pub fn create_pr_title(index: &GitDiffIndex) -> String {
    match &index.sync.default_branch {
        Some(branch) => format!("Create a pull request into {branch}"),
        None => "Create pull request".into(),
    }
}

pub fn view_pr_title(pr: Option<&GitPr>) -> String {
    match pr.filter(|pr| !pr.title.is_empty()) {
        Some(pr) => format!("View PR #{}: {}", pr.number, pr.title),
        None => "View pull request".into(),
    }
}

pub fn view_pr_label(pr: Option<&GitPr>) -> String {
    match pr.filter(|pr| pr.number > 0) {
        Some(pr) => format!("View PR #{}", pr.number),
        None => "View PR".into(),
    }
}

fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

pub fn truncation_label(shown: u64, total: u64) -> Option<String> {
    (shown < total).then(|| format!("Showing {} of {} changes", grouped(shown), grouped(total)))
}

pub fn status_letter(status: GitFileStatus) -> &'static str {
    match status {
        GitFileStatus::Untracked => "U",
        GitFileStatus::Added => "A",
        GitFileStatus::Deleted => "D",
        _ => "M",
    }
}

pub fn side_title(side: DiffSide) -> &'static str {
    match side {
        DiffSide::Staged => "Staged Changes",
        DiffSide::Unstaged => "Changes",
    }
}

pub fn is_active(
    file: &GitChangedFile,
    selected: Option<&(String, Option<DiffSide>)>,
    side: DiffSide,
) -> bool {
    selected.is_some_and(|(relative, kind)| {
        *relative == file.relative && kind.is_none_or(|kind| kind == side)
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrDraft {
    pub title: String,
    pub body: String,
    pub base: String,
    pub head: String,
}

fn first_line(text: &str) -> &str {
    let line = text.split('\n').next().unwrap_or("");
    trim_js(line.strip_suffix('\r').unwrap_or(line))
}

pub fn generated_pr_draft(range: &GitRangeContext, reply: Option<&str>) -> PrDraft {
    let parsed = reply.and_then(parse_pr_content);
    let title = parsed
        .as_ref()
        .map(|content| content.title.clone())
        .filter(|title| !title.is_empty())
        .or_else(|| {
            Some(first_line(&range.commit_summary).to_owned()).filter(|title| !title.is_empty())
        })
        .unwrap_or_else(|| format!("Update {}", range.head));
    let body = parsed
        .map(|content| content.body)
        .filter(|body| !body.is_empty())
        .unwrap_or_else(|| trim_js(&range.commit_summary).to_owned());
    PrDraft {
        title,
        body,
        base: range.base.clone(),
        head: range.head.clone(),
    }
}

pub fn remote_pr_draft(range: &GitRangeContext) -> PrDraft {
    let commits = trim_js(&range.commit_summary);
    let first = first_line(commits);
    let first = first
        .split_once(char::is_whitespace)
        .filter(|(sha, _)| !sha.is_empty() && sha.chars().all(|c| c.is_ascii_hexdigit()))
        .map_or(first, |(_, rest)| rest.trim_start());
    let title = if trim_js(first).is_empty() {
        format!("Changes on {}", range.head)
    } else {
        trim_js(first).to_owned()
    };
    let changes = trim_js(&range.diff_summary);
    let body = [
        (!commits.is_empty()).then(|| format!("## Commits\n\n{commits}")),
        (!changes.is_empty()).then(|| format!("## Changes\n\n{changes}")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join("\n\n");
    PrDraft {
        body: if body.is_empty() { title.clone() } else { body },
        title,
        base: range.base.clone(),
        head: range.head.clone(),
    }
}

pub fn pr_prompt(range: &GitRangeContext) -> String {
    build_pr_content_prompt(&PrPromptInput {
        base_branch: &range.base,
        head_branch: &range.head,
        commit_summary: &range.commit_summary,
        diff_summary: &range.diff_summary,
        diff_patch: &range.diff_patch,
    })
}

pub const TEXT_RUN_CANCELLED: &str = "Text run cancelled";

#[derive(Default)]
pub struct TextRunTicket {
    run_id: std::cell::RefCell<Option<String>>,
    cancelled: std::cell::Cell<bool>,
    finished: std::cell::Cell<bool>,
}

impl TextRunTicket {
    pub fn admitted(&self) -> bool {
        self.run_id.borrow().is_some()
    }

    pub fn cancel(&self, machine: &Machine, cx: &mut gpui::App) {
        if self.cancelled.replace(true) {
            return;
        }
        self.send_cancel(machine, cx);
    }

    fn send_cancel(&self, machine: &Machine, cx: &mut gpui::App) {
        if self.finished.get() {
            return;
        }
        if let Some(run_id) = self.run_id.borrow().clone() {
            machine
                .request::<TextCancel>(TextRunRef { run_id }, cx)
                .detach();
        }
    }
}

pub async fn run_text(
    machine: Machine,
    harness: HarnessId,
    cwd: String,
    purpose: &'static str,
    prompt: String,
    ticket: std::rc::Rc<TextRunTicket>,
    cx: &mut AsyncApp,
) -> Result<String, String> {
    let result = follow_text(machine, harness, cwd, purpose, prompt, &ticket, cx).await;
    ticket.finished.set(true);
    result
}

async fn follow_text(
    machine: Machine,
    harness: HarnessId,
    cwd: String,
    purpose: &'static str,
    prompt: String,
    ticket: &TextRunTicket,
    cx: &mut AsyncApp,
) -> Result<String, String> {
    let params = TextRunParams {
        harness,
        model: None,
        model_settings: Default::default(),
        cwd,
        prompt,
        purpose: purpose.into(),
        ephemeral: true,
        timeout: TextRunTimeout::Git,
        thread_id: None,
    };
    let started = cx
        .update(|cx| machine.request::<TextRun>(params, cx))
        .await
        .map_err(|error| error.to_string())?;
    *ticket.run_id.borrow_mut() = Some(started.run_id.clone());
    if ticket.cancelled.get() {
        cx.update(|cx| ticket.send_cancel(&machine, cx));
        return Err(TEXT_RUN_CANCELLED.into());
    }
    let mut feed = cx
        .update(|cx| {
            machine.subscribe::<TextRunTopic>(
                TextRunRef {
                    run_id: started.run_id.clone(),
                },
                cx,
            )
        })
        .map_err(|error| error.to_string())?;
    while let Some(step) = feed.next().await {
        let view = match step.map_err(|error| error.to_string())? {
            Step::Snapshot { data, .. } | Step::Event { data, .. } => data,
            _ => return Err("Text run subscription ended".into()),
        };
        match view.status {
            TextRunStatus::Done => return Ok(view.text),
            TextRunStatus::Error => {
                return Err(view.error.unwrap_or_else(|| "Text run failed".into()));
            }
            _ => {}
        }
    }
    Err("Text run subscription ended".into())
}
