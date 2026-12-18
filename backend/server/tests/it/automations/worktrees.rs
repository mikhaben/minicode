use std::path::PathBuf;

use minicode_client::Step;
use minicode_protocol::automations::{AutomationIdParams, AutomationRunStatus, AutomationsDelete};
use minicode_protocol::backend::{
    ClientReply, ClientRequestsTopic, ClientRespond, ClientRespondParams, NoParams,
};
use minicode_protocol::sessions::{HostProject, SessionsCreate};
use minicode_protocol::settings::{SettingKey, SettingsSet, SettingsSetParams};
use minicode_protocol::worktrees::{
    CleanupParams, WorktreeCleanup, WorktreesCleanup, WorktreesCreate, WorktreesCreateParams,
};
use serde_json::{Value, json};

use super::DIRECT;
use super::delivery::{
    HELD, HELLO, HOLD, REPORT, REPORTS, fill_history, fire, listed_until, reports, runs, settled,
};
use super::targets::{definition, refused, run_now, until, upsert, write_stopped};
use crate::flow::{Flow, Follower, command, idle, texts};
use crate::support::daemon::{Daemon, TestClient};
use crate::support::fake::Fake;
use crate::workspace::fixtures::Repository;

struct Repo {
    flow: Flow,
    client: TestClient,
    project: HostProject,
    repo: Repository,
}

async fn repo_flow(scenarios: &[&str], env: &[(&str, &str)]) -> Repo {
    let repo = Repository::new().await;
    repo.write("file", "initial\n");
    repo.commit_all("initial").await;
    let fake = Fake::claude(scenarios);
    let mut options = fake.options();
    options.env.extend(repo.daemon_env());
    options.env.extend(
        env.iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned())),
    );
    let flow = Flow {
        daemon: Daemon::start(options),
        fake,
        project_dir: repo.root.clone(),
    };
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    Repo {
        flow,
        client,
        project,
        repo,
    }
}

fn real(path: &str) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

impl Repo {
    async fn worktree(&self, branch: &str) -> String {
        self.client
            .call::<WorktreesCreate>(WorktreesCreateParams {
                project_id: self.project.id.clone(),
                branch: branch.to_owned(),
                base: None,
                existing: None,
                cwd: None,
                app: None,
            })
            .await
            .unwrap()
            .worktree
            .path
    }

    async fn session(&self, command_id: &str, worktree: Option<&str>) -> String {
        let mut params = json!({ "projectId": self.project.id, "harness": "claude",
            "model": "claude:sonnet-5", "runtimeMode": "supervised" });
        if let Some(worktree) = worktree {
            params["worktreeCwd"] = json!(worktree);
        }
        command::<SessionsCreate>(&self.client, command_id, params)
            .await
            .unwrap()
            .session_id
    }

    async fn save(&self, id: &str, target: &str, mode: &str) -> Value {
        let mut automation = definition(id, "Daily", "Say hello", &self.project.cwd, target);
        automation["workspaceMode"] = json!(mode);
        automation["fallbackModels"] = json!([]);
        upsert(&self.client, automation).await.unwrap()
    }

    async fn works_in(&self, session: &str) -> PathBuf {
        let session = Follower::new(&self.client, session).await.value.session;
        let cwd = session
            .worktree_cwd
            .filter(|cwd| !cwd.is_empty())
            .unwrap_or(session.cwd);
        real(&cwd)
    }

    async fn run_works_in(&self, command_id: &str, id: &str) -> PathBuf {
        let run = run_now(&self.client, command_id, id).await.unwrap();
        self.works_in(&run.session_id.unwrap()).await
    }

    async fn set(&self, key: SettingKey, value: Value) {
        self.client
            .call::<SettingsSet>(SettingsSetParams { key, value })
            .await
            .unwrap();
    }

    async fn cleanup(&self, apply: bool) -> WorktreeCleanup {
        let mut requests = self
            .client
            .subscribe::<ClientRequestsTopic>(NoParams {})
            .await
            .unwrap();
        let cleanup = self.client.call::<WorktreesCleanup>(CleanupParams {
            project_id: Some(self.project.id.clone()),
            apply: Some(apply),
        });
        tokio::pin!(cleanup);
        loop {
            tokio::select! {
                done = &mut cleanup => return done.unwrap(),
                step = requests.next_or_quiet() => {
                    let (Some(Step::Snapshot { data, .. }) | Some(Step::Event { data, .. })) = step
                    else {
                        continue;
                    };
                    for request in data.requests {
                        let _ = self
                            .client
                            .call::<ClientRespond>(ClientRespondParams {
                                request_id: request.request_id,
                                reply: ClientReply::Result(json!({ "blockers": [] })),
                            })
                            .await;
                    }
                }
            }
        }
    }

    async fn reported(&self, target: &str, times: usize) {
        Follower::new(&self.client, target)
            .await
            .until("the target took the report", |value| {
                idle(value) && texts(value, "assistant").len() >= times
            })
            .await;
    }

    async fn finished_run(&self, command_id: &str, id: &str) -> (String, PathBuf) {
        run_now(&self.client, command_id, id).await.unwrap();
        let (_, run) = settled(&self.client, id, AutomationRunStatus::Succeeded).await;
        let session = run.session_id.unwrap();
        let cwd = self.works_in(&session).await;
        (session, cwd)
    }

    async fn delete(&self, id: &str) {
        self.client
            .call::<AutomationsDelete>(AutomationIdParams {
                id: id.to_owned(),
                app: None,
            })
            .await
            .unwrap();
    }

    async fn worktrees(&self) -> usize {
        self.repo
            .git(&["worktree", "list", "--porcelain"])
            .await
            .lines()
            .filter(|line| line.starts_with("worktree "))
            .count()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn wt1_wt2_a_run_session_works_where_its_target_works() {
    let r = repo_flow(&[HELD, HELD], &[("MINICODE_TEST_PAUSE", HOLD)]).await;
    let here = r.session("create-here", None).await;
    let tree = r.worktree("feature").await;
    let there = r.session("create-there", Some(&tree)).await;
    r.save("here", &here, "current").await;
    r.save("there", &there, "current").await;
    assert_eq!(
        r.run_works_in("run-here", "here").await,
        real(&r.project.cwd)
    );
    assert_eq!(r.run_works_in("run-there", "there").await, real(&tree));
}

#[tokio::test(flavor = "multi_thread")]
async fn wt3_wt15_wt16_fresh_worktrees_start_at_the_targets_head_and_outlive_the_automation() {
    let r = repo_flow(&[HELD, HELD], &[("MINICODE_TEST_PAUSE", HOLD)]).await;
    let tree = r.worktree("feature").await;
    std::fs::write(PathBuf::from(&tree).join("feature.txt"), "on feature\n").unwrap();
    r.repo
        .git_in(std::path::Path::new(&tree), &["add", "feature.txt"])
        .await;
    r.repo
        .git_in(
            std::path::Path::new(&tree),
            &["commit", "-qm", "only on feature"],
        )
        .await;
    let target = r.session("create-target", Some(&tree)).await;
    let saved = r.save("fresh", &target, "worktree").await;
    assert_eq!(saved["workspaceMode"], "worktree", "{saved}");

    let first = r.run_works_in("run-1", "fresh").await;
    let second = r.run_works_in("run-2", "fresh").await;
    for cwd in [&first, &second] {
        assert_ne!(cwd, &real(&tree));
        assert_ne!(cwd, &real(&r.project.cwd));
        assert!(cwd.join("feature.txt").exists(), "{cwd:?}");
    }
    assert_ne!(first, second);
    assert_eq!(r.worktrees().await, 4);

    r.client
        .call::<AutomationsDelete>(AutomationIdParams {
            id: "fresh".to_owned(),
            app: None,
        })
        .await
        .unwrap();
    assert!(first.exists() && second.exists());
    assert_eq!(r.worktrees().await, 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn wt5_wt6_a_fresh_worktree_run_that_cannot_start_fails_without_direct_delivery() {
    let r = repo_flow(&[], &[DIRECT]).await;
    let target = r.session("create-target", None).await;
    r.save("refused", &target, "worktree").await;
    fire(&r.client, "run-refused", "refused").await;
    let (failed, run) = settled(&r.client, "refused", AutomationRunStatus::Failed).await;
    assert_eq!(failed.failed_in_a_row, 1);
    assert_eq!(run.session_id, None, "{run:?}");
    assert_eq!(r.worktrees().await, 1, "the unused worktree is removed");

    r.repo.git(&["branch", "doomed"]).await;
    let mut based = definition("based", "Based", "Say hello", &r.project.cwd, &target);
    based["workspaceMode"] = json!("worktree");
    based["worktreeBase"] = json!("doomed");
    upsert(&r.client, based).await.unwrap();
    r.repo.git(&["branch", "-D", "doomed"]).await;
    fire(&r.client, "run-based", "based").await;
    let (failed, run) = settled(&r.client, "based", AutomationRunStatus::Failed).await;
    assert_eq!(failed.failed_in_a_row, 1);
    assert_eq!(run.session_id, None, "{run:?}");
    assert!(run.error.is_some_and(|error| !error.is_empty()));

    let value = Follower::new(&r.client, &target).await.value;
    assert!(reports(&value).is_empty(), "no direct delivery");
    let error = refused(
        upsert(
            &r.client,
            json!({ "id": "based", "name": "Based", "prompt": "Say hello", "harness": "claude",
                "model": "claude:sonnet-5", "cwd": r.project.cwd, "workspaceMode": "worktree",
                "worktreeBase": "doomed", "scheduleKind": "hourly", "minute": 0,
                "time": "09:00", "dayOfWeek": 1, "missedRunGraceMinutes": 0, "enabled": false,
                "triggers": [{ "id": "hourly", "kind": "time", "scheduleKind": "hourly",
                    "minute": 0, "time": "09:00", "dayOfWeek": 1 }] }),
        )
        .await,
    );
    assert!(error.message.contains("doomed"), "CL12: {error:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn wt8_cl5_a_target_without_its_worktree_fails_before_anything_starts() {
    let mut r = repo_flow(&[], &[]).await;
    let tree = r.worktree("gone").await;
    let target = r.session("create-target", Some(&tree)).await;
    r.save("daily", &target, "current").await;
    drop(r.client);
    r.flow.daemon.stop();
    r.repo.git(&["worktree", "remove", "--force", &tree]).await;
    write_stopped(
        &r.flow,
        "UPDATE sessions SET body = json_set(body, '$.session.worktreeRemoved', json('true')) \
         WHERE id = ?1",
        &[&target],
    );
    r.flow.daemon.restart();
    r.client = r.flow.daemon.connect_desktop(None).await;

    let title = until(&r.client, "daily", |_| true)
        .await
        .target_session
        .unwrap()
        .title
        .unwrap();
    fire(&r.client, "run-1", "daily").await;
    let (failed, run) = settled(&r.client, "daily", AutomationRunStatus::Failed).await;
    assert_eq!(failed.failed_in_a_row, 1);
    assert_eq!(run.session_id, None, "{run:?}");
    assert_eq!(
        run.error.as_deref(),
        Some(format!("{title} has no working copy").as_str())
    );
    let value = Follower::new(&r.client, &target).await.value;
    assert!(reports(&value).is_empty());

    let mut again = definition("again", "Again", "Say hello", &r.project.cwd, &target);
    again["fallbackModels"] = json!([]);
    let error = refused(upsert(&r.client, again).await);
    assert_eq!(
        error.reason.as_deref(),
        Some("automation_target_no_working_copy")
    );
    assert!(error.message.contains("has no working copy"), "{error:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn wt12_a_finished_runs_worktree_goes_by_the_users_rules_and_its_session_still_opens() {
    let mut r = repo_flow(&[HELLO], &[]).await;
    let mut chat = definition("chat", "Chat", "Say hello", &r.project.cwd, "");
    chat.as_object_mut().unwrap().remove("targetSessionId");
    chat["workspaceMode"] = json!("worktree");
    chat["fallbackModels"] = json!([]);
    upsert(&r.client, chat).await.unwrap();
    let (session, cwd) = r.finished_run("run-1", "chat").await;
    r.set(SettingKey::WorktreesKeepUnpushed, json!(false)).await;
    r.set(SettingKey::WorktreesSettledDays, json!(0)).await;
    drop(r.client);
    r.flow.daemon.stop();
    r.flow.daemon.restart();
    r.client = r.flow.daemon.connect_desktop(None).await;
    r.cleanup(true).await;
    assert!(!cwd.exists(), "{cwd:?}");
    let history = runs(&r.client, "chat").await;
    assert_eq!(history[0].session_id.as_deref(), Some(session.as_str()));
    let opened = Follower::new(&r.client, &session).await;
    assert_eq!(opened.value.session.id, session);
}

#[tokio::test(flavor = "multi_thread")]
async fn wt13_wt14_a_trimmed_runs_worktree_goes_only_by_the_delete_with_session_rule() {
    let mut r = repo_flow(&[HELLO, REPORTS, HELLO, HELLO, REPORT], &[]).await;
    r.repo.git(&["push", "-q", "origin", "HEAD"]).await;
    let target = r.session("create-target", None).await;
    r.save("fresh", &target, "worktree").await;
    let (clean, clean_cwd) = r.finished_run("run-1", "fresh").await;
    r.reported(&target, 1).await;
    let (dirty, dirty_cwd) = r.finished_run("run-2", "fresh").await;
    r.reported(&target, 2).await;
    std::fs::write(dirty_cwd.join("file"), "changed\n").unwrap();

    drop(r.client);
    r.flow.daemon.stop();
    fill_history(&r.flow, "fresh");
    r.flow.daemon.restart();
    r.client = r.flow.daemon.connect_desktop(None).await;
    r.finished_run("run-3", "fresh").await;
    listed_until(&r.client, &r.project, |rows| {
        !rows.contains_key(&clean) && !rows.contains_key(&dirty)
    })
    .await;
    r.cleanup(true).await;
    assert!(
        clean_cwd.exists() && dirty_cwd.exists(),
        "WT14: the rule is off"
    );

    r.set(SettingKey::WorktreesDeleteWithSession, json!(true))
        .await;
    r.cleanup(true).await;
    assert!(!clean_cwd.exists(), "WT13: clean and pushed goes");
    assert!(dirty_cwd.exists(), "WT13: uncommitted work stays");
}

#[tokio::test(flavor = "multi_thread")]
async fn wt16_deleting_an_automation_removes_no_worktree_with_the_rules_on() {
    let mut r = repo_flow(&[HELLO, REPORTS, HELLO], &[]).await;
    r.repo.git(&["push", "-q", "origin", "HEAD"]).await;
    let target = r.session("create-target", None).await;
    r.save("fresh", &target, "worktree").await;
    let (first, first_cwd) = r.finished_run("run-1", "fresh").await;
    r.reported(&target, 1).await;
    let (second, second_cwd) = r.finished_run("run-2", "fresh").await;
    r.reported(&target, 2).await;
    r.set(SettingKey::WorktreesDeleteWithSession, json!(true))
        .await;
    r.set(SettingKey::WorktreesKeepUnpushed, json!(false)).await;
    r.delete("fresh").await;
    drop(r.client);
    r.flow.daemon.stop();
    r.flow.daemon.restart();
    r.client = r.flow.daemon.connect_desktop(None).await;
    let listed = listed_until(&r.client, &r.project, |rows| {
        rows.contains_key(&first) && rows.contains_key(&second)
    })
    .await;
    assert!(listed.contains_key(&target));
    r.cleanup(true).await;
    assert!(first_cwd.exists() && second_cwd.exists());
    assert_eq!(r.worktrees().await, 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_existing_worktree_named_through_a_link_or_a_trailing_slash_is_kept() {
    let r = repo_flow(&[], &[]).await;
    let tree = r.worktree("kept").await;
    let link = r.repo.root.parent().unwrap().join("kept-link");
    std::os::unix::fs::symlink(&tree, &link).unwrap();
    r.session("create-in-tree", Some(&tree)).await;
    let mut existing = definition("existing", "Existing", "Say hello", &r.project.cwd, "");
    existing.as_object_mut().unwrap().remove("targetSessionId");
    existing["workspaceMode"] = json!("existing");
    existing["worktreeCwd"] = json!(format!("{}/", link.display()));
    existing["fallbackModels"] = json!([]);
    let saved = upsert(&r.client, existing).await.unwrap();
    assert_eq!(saved["worktreeCwd"], json!(tree), "{saved}");
    r.set(SettingKey::WorktreesKeepUnpushed, json!(false)).await;
    r.set(SettingKey::WorktreesDeleteUnchanged, json!(true))
        .await;
    let inspected = r.cleanup(false).await;
    let entry = inspected
        .entries
        .iter()
        .find(|entry| real(&entry.path) == real(&tree))
        .unwrap_or_else(|| panic!("{inspected:?}"));
    assert_eq!(
        (entry.outcome.as_str(), entry.reason.as_str()),
        ("kept", "An automation runs in this worktree")
    );
}
