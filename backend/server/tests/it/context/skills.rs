use minicode_client::Step;
use minicode_protocol::context::{
    CommandKind, CommandsList, CommandsListParams, SkillsTopic, SkillsTopicParams,
};
use minicode_protocol::sessions::{ProjectsOpen, ProjectsOpenParams, SessionsCreate, SessionsSend};

use crate::support::daemon::{Daemon, DaemonOptions, TestClient};
use crate::support::fake::{Fake, stdin};

#[tokio::test]
async fn a_fifo_skill_never_hangs_the_skill_list() {
    let daemon = Daemon::start(DaemonOptions::default());
    let project = daemon.sandbox().root().join("project");
    let skills = project.join(".claude/skills");
    std::fs::create_dir_all(skills.join("good")).unwrap();
    std::fs::write(
        skills.join("good/SKILL.md"),
        "---\nname: good\ndescription: A readable skill\n---\nBody\n",
    )
    .unwrap();
    std::fs::create_dir_all(skills.join("stuck")).unwrap();
    let made = std::process::Command::new("/usr/bin/mkfifo")
        .arg(skills.join("stuck/SKILL.md"))
        .status()
        .unwrap();
    assert!(made.success());
    let client = daemon.connect().await;
    let opened = client
        .call::<ProjectsOpen>(ProjectsOpenParams {
            app: None,
            cwd: project.display().to_string(),
        })
        .await
        .unwrap();
    let mut topic = client
        .subscribe::<SkillsTopic>(SkillsTopicParams {
            project_id: Some(opened.id),
        })
        .await
        .unwrap();
    let list = match topic.next().await {
        Step::Snapshot { data, .. } => data,
        other => panic!("the skills topic opened with {other:?}"),
    };
    let names: Vec<&str> = list
        .skills
        .iter()
        .map(|skill| skill.name.as_str())
        .collect();
    assert_eq!(names, ["good"], "{list:?}");
}

fn skill_file(folder: &std::path::Path, dir: &str, name: &str) {
    let folder = folder.join(dir);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {name}\n---\nBody\n"),
    )
    .unwrap();
}

struct Skills {
    app: std::path::PathBuf,
}

impl Skills {
    fn new(daemon: &Daemon) -> Skills {
        let (root, home) = (daemon.sandbox().root(), daemon.sandbox().home());
        let repo = root.join("repo");
        let app = repo.join("app");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        skill_file(&app.join(".claude/skills"), "claudes", "claudes");
        skill_file(&app.join(".codex/skills"), "codexs", "codexs");
        skill_file(&app.join(".pi/skills"), "pis", "pis");
        skill_file(&app.join(".opencode/skills"), "opencodes", "opencodes");
        skill_file(&repo.join(".agents/skills"), "shared", "shared");
        skill_file(&repo.join(".pi/skills"), "outer-pi", "outer-pi");
        std::os::unix::fs::symlink(
            repo.join(".agents/skills/shared"),
            app.join(".claude/skills/linked"),
        )
        .unwrap();
        skill_file(&app.join(".agents/skills"), "dup", "dup");
        skill_file(&home.join(".claude/skills"), "dup", "dup");
        skill_file(&home.join(".agents/skills"), "mine", "mine");
        skill_file(&home.join(".gemini/config/skills"), "gems", "gems");
        Skills { app }
    }
}

async fn picked(client: &TestClient, project: &str, harness: &str, model: &str) -> Vec<String> {
    let params = serde_json::json!({ "projectId": project, "harness": harness,
        "model": model, "runtimeMode": "supervised" });
    let session = crate::flow::command::<SessionsCreate>(client, harness, params)
        .await
        .unwrap()
        .session_id;
    let commands = client
        .call::<CommandsList>(CommandsListParams {
            app: None,
            session_id: session,
        })
        .await
        .unwrap();
    commands
        .into_iter()
        .filter(|command| command.kind == CommandKind::File)
        .map(|command| {
            assert_eq!(command.source, harness);
            command.name
        })
        .collect()
}

#[tokio::test]
async fn the_picker_offers_only_the_skills_its_harness_loads() {
    let daemon = Daemon::start(DaemonOptions::default());
    let skills = Skills::new(&daemon);
    let client = daemon.connect().await;
    let opened = client
        .call::<ProjectsOpen>(ProjectsOpenParams {
            app: None,
            cwd: skills.app.display().to_string(),
        })
        .await
        .unwrap();
    assert_eq!(
        picked(&client, &opened.id, "claude", "claude:sonnet-5").await,
        ["claudes", "dup", "shared"]
    );
    assert_eq!(
        picked(&client, &opened.id, "codex", "codex:gpt-5.6").await,
        ["codexs", "dup", "mine", "shared"]
    );
    assert_eq!(
        picked(
            &client,
            &opened.id,
            "antigravity",
            "antigravity:gemini-3.5-pro"
        )
        .await,
        ["dup", "gems", "mine", "shared"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_commands_list_merges_native_commands_without_duplicating_skills_or_compact() {
    let agy = Fake::new("agy", &["antigravity/52-commands.jsonl"]);
    let daemon = Daemon::start(agy.options());
    let skills = Skills::new(&daemon);
    let client = daemon.connect().await;
    let opened = client
        .call::<ProjectsOpen>(ProjectsOpenParams {
            app: None,
            cwd: skills.app.display().to_string(),
        })
        .await
        .unwrap();
    let params = serde_json::json!({
        "projectId": opened.id,
        "harness": "antigravity",
        "model": "antigravity:gemini-3.5-pro",
        "runtimeMode": "supervised"
    });
    let session = crate::flow::command::<SessionsCreate>(&client, "agy-cmd", params)
        .await
        .unwrap()
        .session_id;
    let commands = client
        .call::<CommandsList>(CommandsListParams {
            app: None,
            session_id: session,
        })
        .await
        .unwrap();
    let native: Vec<&str> = commands
        .iter()
        .filter(|command| command.kind == CommandKind::Native)
        .map(|command| command.name.as_str())
        .collect();
    assert_eq!(native, ["goal", "usage"], "{commands:#?}");
    let files: Vec<&str> = commands
        .iter()
        .filter(|command| command.kind == CommandKind::File)
        .map(|command| command.name.as_str())
        .collect();
    assert_eq!(files, ["dup", "gems", "mine", "shared"], "{commands:#?}");
    let compacts: Vec<_> = commands
        .iter()
        .filter(|command| command.name == "compact")
        .collect();
    assert_eq!(compacts.len(), 1, "{compacts:#?}");
    assert_eq!(compacts[0].kind, CommandKind::App);
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_prompt_does_not_inline_skill_body_twice() {
    let agy = Fake::new("agy", &["antigravity/01-plain-turn.jsonl"]);
    let daemon = Daemon::start(agy.options());
    let skills = Skills::new(&daemon);
    let client = daemon.connect().await;
    let opened = client
        .call::<ProjectsOpen>(ProjectsOpenParams {
            app: None,
            cwd: skills.app.display().to_string(),
        })
        .await
        .unwrap();
    let params = serde_json::json!({
        "projectId": opened.id,
        "harness": "antigravity",
        "model": "gemini-3.5-pro",
        "runtimeMode": "full-access"
    });
    let session = crate::flow::command::<SessionsCreate>(&client, "agy-skill-create", params)
        .await
        .unwrap()
        .session_id;
    let mut follower = crate::flow::Follower::new(&client, &session).await;
    crate::flow::command::<SessionsSend>(
        &client,
        "agy-skill-send",
        serde_json::json!({"sessionId": session, "text": "/mine check this"}),
    )
    .await
    .unwrap();
    follower
        .until("turn settled", |snapshot| {
            crate::flow::idle(snapshot)
                && crate::flow::texts(snapshot, "assistant") == ["Hello, world."]
        })
        .await;
    let prompts: Vec<String> = stdin(&agy.log())
        .into_iter()
        .filter(|frame| frame["method"] == "session/prompt")
        .map(|frame| frame["params"]["prompt"].to_string())
        .collect();
    assert_eq!(prompts.len(), 1, "{prompts:#?}");
    assert!(prompts[0].contains("/mine check this"), "{}", prompts[0]);
    assert!(
        !prompts[0].contains("The user invoked skill(s)"),
        "antigravity expands skills natively, so Minicode must not inline SKILL.md: {}",
        prompts[0]
    );
}
