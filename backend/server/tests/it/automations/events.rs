use std::path::PathBuf;

use jiff::Timestamp;
use minicode_client::{RawRequest, Step};
use minicode_protocol::automations::{
    Automation, AutomationIdParams, AutomationRun, AutomationRunStatus, AutomationsRunsList,
    AutomationsUpsert,
};
use minicode_protocol::inbox::{InboxSnapshot, InboxTopic, InboxTopicParams};
use minicode_protocol::notifications::{
    Notification, NotificationKind, NotificationsTopic, NotificationsTopicParams,
};
use minicode_protocol::sessions::{QueueStatus, SessionStatus, SessionsCancel};
use minicode_protocol::settings::{SettingKey, SettingsSet, SettingsSetParams};
use minicode_protocol::{AppId, Method};
use minicode_testkit::gh::GhRule;
use serde_json::{Value, json};

use crate::flow::{Flow, Follower, command, create, github_repository, send, summary};
use crate::support::daemon::{Daemon, TestClient};
use crate::support::fake::{Fake, user_texts};
use crate::support::logs::{of, read_folder};
use crate::support::pause::wait_for;
use crate::workspace::fixtures::FakeGh;

mod issues;
mod reviews;

const LISTED: &str = "inbox.poll.triggers";
const DISPLAYED: &str = "inbox.poll.completed";

const OLD: &str = "2020-01-01T00:00:00Z";
const WAIT_SECONDS: i64 = 60;

#[derive(Clone, Default)]
struct Answers {
    everything: Vec<(u64, String)>,
    assigned: Vec<(u64, String)>,
    open: Vec<(u64, String)>,
    everything_fails: bool,
    bugs: Vec<u64>,
    reviews: Vec<(u64, String)>,
    reviews_next: Vec<(u64, String)>,
    assigned_prs: Vec<(u64, String)>,
    assigned_open: Vec<(u64, String)>,
    reviews_fail: bool,
}

fn now_text() -> String {
    Timestamp::now().to_string()
}

fn page(items: &[(u64, String)]) -> String {
    labelled_page(items, &[])
}

fn labelled_page(items: &[(u64, String)], bugs: &[u64]) -> String {
    let items: Vec<Value> = items
        .iter()
        .map(|(number, created)| {
            let labels = if bugs.contains(number) {
                json!([{ "name": "bug", "color": "d73a4a" }])
            } else {
                json!([])
            };
            json!({
                "number": number, "title": format!("Issue {number}"),
                "html_url": format!("https://github.com/acme/app/issues/{number}"),
                "state": "open", "created_at": created, "updated_at": created, "labels": labels,
                "assignees": [], "user": {"login": "octo"},
                "repository_url": "https://api.github.com/repos/acme/app",
            })
        })
        .collect();
    json!({ "total_count": items.len(), "incomplete_results": false, "items": items }).to_string()
}

fn pr_page(items: &[(u64, String)], total: usize) -> String {
    let items: Vec<Value> = items
        .iter()
        .map(|(number, created)| {
            json!({
                "number": number, "title": format!("Pull request {number}"),
                "html_url": format!("https://github.com/acme/app/pull/{number}"),
                "state": "open", "created_at": created, "updated_at": created, "labels": [],
                "assignees": [], "user": {"login": "octo", "type": "User"}, "draft": false,
                "pull_request": {},
                "repository_url": "https://api.github.com/repos/acme/app",
            })
        })
        .collect();
    json!({ "total_count": total, "incomplete_results": false, "items": items }).to_string()
}

const REVIEW_SEARCH: &str = "is:pr is:open user-review-requested:@me repo:acme/app";
const ASSIGNED_PR_SEARCH: &str = "is:pr is:open assignee:@me repo:acme/app";
const ASSIGNED_ISSUE_SEARCH: &str = "is:issue is:open assignee:@me repo:acme/app";

fn search(q: &str, stdout: String) -> GhRule {
    FakeGh::rule(
        &[
            "api",
            "--hostname",
            "github.com",
            "--method",
            "GET",
            "search/issues",
            "-f",
            &format!("q={q}"),
        ],
        &stdout,
    )
}

fn rules(answers: &Answers) -> Vec<GhRule> {
    let mut everything = search(
        "is:issue repo:acme/app",
        labelled_page(&answers.everything, &answers.bugs),
    );
    if answers.everything_fails {
        everything.stdout = String::new();
        everything.stderr = "HTTP 502: bad gateway".to_owned();
        everything.exit = 1;
    }
    let total = answers.reviews.len() + answers.reviews_next.len();
    let mut reviews = search(REVIEW_SEARCH, pr_page(&answers.reviews, total));
    if answers.reviews_fail {
        reviews.stdout = String::new();
        reviews.stderr = "HTTP 502: bad gateway".to_owned();
        reviews.exit = 1;
    }
    let mut second = search(REVIEW_SEARCH, pr_page(&answers.reviews_next, total));
    second.args.extend(["-f".to_owned(), "page=2".to_owned()]);
    let mut rules = vec![
        everything,
        second,
        reviews,
        search(
            ASSIGNED_PR_SEARCH,
            pr_page(&answers.assigned_prs, answers.assigned_prs.len()),
        ),
        search(ASSIGNED_ISSUE_SEARCH, page(&answers.assigned_open)),
        search("is:issue is:open repo:acme/app", page(&answers.open)),
        search(
            "is:issue assignee:@me repo:acme/app",
            page(&answers.assigned),
        ),
        search("is:pr repo:acme/app", page(&[])),
        search("is:pr is:open repo:acme/app", page(&[])),
        search("is:pr assignee:@me repo:acme/app", page(&[])),
        FakeGh::rule(
            &[
                "api",
                "--hostname",
                "github.com",
                "--method",
                "GET",
                "notifications",
            ],
            "[]",
        ),
    ];
    rules.extend(FakeGh::signed_in());
    rules
}

struct Rig {
    flow: Flow,
    gh: FakeGh,
    client: TestClient,
    pokes: std::cell::Cell<u64>,
    scope: std::cell::RefCell<Value>,
}

fn scope_value(projects: &[&str], assigned: bool, open: bool) -> Value {
    json!({
        "projects": projects, "project": "",
        "filters": {"assignedToMe": assigned, "hiddenProjects": [], "hiddenKinds": [],
            "time": "all",
            "status": {"open": open, "draft": false, "closed": false, "merged": false}},
    })
}

impl Rig {
    async fn start(scenarios: &[&str], answers: &Answers, env: &[(&str, &str)]) -> Rig {
        let fake = Fake::claude(scenarios);
        let mut options = fake.options();
        options
            .env
            .push(("MINICODE_LOG".to_owned(), "debug".to_owned()));
        options.env.extend(
            env.iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned())),
        );
        let mut daemon = Daemon::new(options);
        let gh = FakeGh::new(daemon.sandbox().root(), &rules(answers));
        daemon.add_env(gh.env());
        daemon.launch();
        let project_dir = github_repository(&daemon, "project");
        let client = daemon.connect_desktop(None).await;
        Rig {
            flow: Flow {
                daemon,
                fake,
                project_dir,
            },
            gh,
            client,
            pokes: std::cell::Cell::new(0),
            scope: std::cell::RefCell::new(scope_value(&[], false, false)),
        }
    }

    fn answer(&self, answers: &Answers) {
        let next = self.gh.scenario.with_extension("next");
        std::fs::write(&next, serde_json::to_vec(&rules(answers)).unwrap()).unwrap();
        std::fs::rename(&next, &self.gh.scenario).unwrap();
    }

    async fn set_scope(&self, scope: Value) {
        self.scope.replace(scope);
        self.poke().await;
    }

    async fn poke(&self) {
        let mut scope = self.scope.borrow().clone();
        self.pokes.set(self.pokes.get() + 1);
        scope["filters"]["hiddenProjects"] = json!([format!("/poke-{}", self.pokes.get())]);
        self.client
            .call::<SettingsSet>(SettingsSetParams {
                key: SettingKey::InboxScope,
                value: scope,
            })
            .await
            .unwrap();
    }

    fn lists(&self) -> usize {
        self.logged(LISTED)
    }

    fn logged(&self, event: &str) -> usize {
        of(&read_folder(&self.flow.daemon.data("logs")), event).len()
    }

    async fn display_rounds(&self, count: usize) {
        let target = self.logged(DISPLAYED) + count;
        let deadline = Timestamp::now().as_second() + WAIT_SECONDS;
        while self.logged(DISPLAYED) < target {
            assert!(
                Timestamp::now().as_second() < deadline,
                "the poll finished {} of {target} display lists",
                self.logged(DISPLAYED)
            );
            self.poke().await;
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    async fn rounds(&self, count: usize, quiet: Option<&str>) {
        let target = self.lists() + count;
        let deadline = Timestamp::now().as_second() + WAIT_SECONDS;
        while self.lists() < target {
            if let Some(id) = quiet {
                let started = runs(&self.client, id).await;
                assert!(started.is_empty(), "the list started a run: {started:?}");
            }
            assert!(
                Timestamp::now().as_second() < deadline,
                "the poll finished {} of {target} trigger lists",
                self.lists()
            );
            self.poke().await;
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    async fn logged_rounds(&self, event: &str, count: usize, quiet: Option<&str>) {
        let target = self.logged(event) + count;
        let deadline = Timestamp::now().as_second() + WAIT_SECONDS;
        while self.logged(event) < target {
            if let Some(id) = quiet {
                let started = runs(&self.client, id).await;
                assert!(started.is_empty(), "the list started a run: {started:?}");
            }
            assert!(
                Timestamp::now().as_second() < deadline,
                "the poll logged {} of {target} {event}",
                self.logged(event)
            );
            self.poke().await;
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    fn searches(&self) -> Vec<String> {
        self.gh
            .calls()
            .iter()
            .flat_map(|call| call.args.iter())
            .filter_map(|arg| arg.strip_prefix("q=").map(str::to_owned))
            .collect()
    }

    fn rows(&self, sql: &str) -> Vec<String> {
        let db = rusqlite::Connection::open(self.flow.daemon.data("db/host.db")).unwrap();
        let mut statement = db.prepare(sql).unwrap();
        statement
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    async fn until_rows(&self, sql: &str, count: usize) {
        let deadline = Timestamp::now().as_second() + WAIT_SECONDS;
        while self.rows(sql).len() != count {
            assert!(
                Timestamp::now().as_second() < deadline,
                "{sql} answered {:?}, not {count} rows",
                self.rows(sql)
            );
            self.poke().await;
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    async fn until(&self, id: &str, done: impl Fn(&[AutomationRun]) -> bool) -> Vec<AutomationRun> {
        self.until_as(&self.client, id, done).await
    }

    async fn until_as(
        &self,
        client: &TestClient,
        id: &str,
        done: impl Fn(&[AutomationRun]) -> bool,
    ) -> Vec<AutomationRun> {
        let deadline = Timestamp::now().as_second() + WAIT_SECONDS;
        loop {
            let found = runs(client, id).await;
            if done(&found) {
                return found;
            }
            assert!(
                Timestamp::now().as_second() < deadline,
                "automation {id}'s runs never got there: {found:?}"
            );
            self.poke().await;
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }
}

fn on_issues(id: &str, cwd: &str) -> Value {
    json!({
        "id": id, "name": "On issues", "prompt": "Triage it", "harness": "claude",
        "model": "claude:sonnet-5", "cwd": cwd, "workspaceMode": "current",
        "runtimeMode": "supervised", "scheduleKind": "hourly", "minute": 0, "time": "09:00",
        "dayOfWeek": 1, "missedRunGraceMinutes": 0, "enabled": true,
        "triggers": [{ "id": "issues", "kind": "github", "event": "issue_opened" }],
    })
}

async fn upsert(client: &TestClient, automation: Value) -> Automation {
    serde_json::from_value(
        client
            .request(RawRequest {
                method: AutomationsUpsert::NAME.to_owned(),
                params: json!({ "automation": automation }),
                command_id: None,
                env: None,
            })
            .await
            .unwrap(),
    )
    .unwrap()
}

async fn runs(client: &TestClient, id: &str) -> Vec<AutomationRun> {
    client
        .call::<AutomationsRunsList>(AutomationIdParams {
            app: None,
            id: id.to_owned(),
        })
        .await
        .unwrap()
}

fn count(runs: &[AutomationRun], status: AutomationRunStatus) -> usize {
    runs.iter().filter(|run| run.status == status).count()
}

fn numbered(numbers: std::ops::RangeInclusive<u64>) -> Vec<(u64, String)> {
    numbers.map(|number| (number, now_text())).collect()
}

fn issue_number(run: &AutomationRun) -> u64 {
    let key = run.event_key.as_deref().unwrap();
    key.rsplit(':').next().unwrap().parse().unwrap()
}
