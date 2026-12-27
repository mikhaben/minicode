use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn a_session_starts_a_child_answers_it_and_hears_its_outcome() {
    child_lifecycle(ChildCheckout::Inherited).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_in_another_non_git_folder_keeps_its_parent_and_reports() {
    child_lifecycle(ChildCheckout::Folder).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_in_another_projects_new_worktree_keeps_its_parent_and_work() {
    child_lifecycle(ChildCheckout::NewWorktree).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_in_another_projects_existing_worktree_keeps_its_parent_and_work() {
    child_lifecycle(ChildCheckout::ExistingWorktree).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_without_a_target_inherits_the_parents_actual_worktree() {
    child_lifecycle(ChildCheckout::InheritedWorktree).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_explicit_project_selects_its_folder_instead_of_the_parents_worktree() {
    child_lifecycle(ChildCheckout::ExplicitProject).await;
}

#[derive(Clone, Copy)]
enum ChildCheckout {
    Inherited,
    Folder,
    NewWorktree,
    ExistingWorktree,
    InheritedWorktree,
    ExplicitProject,
}

async fn child_lifecycle(checkout: ChildCheckout) {
    let repo = if !matches!(checkout, ChildCheckout::Inherited | ChildCheckout::Folder) {
        let repo = Repository::new().await;
        repo.write("CLAUDE.md", "Target project instructions\n");
        repo.write(
            ".mcp.json",
            r#"{"mcpServers":{"target":{"url":"https://target.invalid/mcp"}}}"#,
        );
        repo.commit_all("project context").await;
        Some(repo)
    } else {
        None
    };
    let fake = Fake::claude(&["agents/parent.jsonl", "agents/child.jsonl"])
        .with_catalog("claude/22-catalog.jsonl");
    let mut variables = repo.as_ref().map_or_else(Vec::new, Repository::daemon_env);
    variables.extend([
        (LOG_CWD_ENV.to_owned(), "1".to_owned()),
        (
            "MINICODE_TEST_PAUSE".to_owned(),
            "agents.parent_turn,agents.attention_turn".to_owned(),
        ),
    ]);
    let variables: Vec<_> = variables
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let flow = Flow::with_fake(fake, &variables);
    let target = match checkout {
        ChildCheckout::Inherited => flow.project_dir.clone(),
        ChildCheckout::Folder => {
            let target = flow.daemon.sandbox().root().join("another project");
            std::fs::create_dir(&target).unwrap();
            std::fs::write(target.join("CLAUDE.md"), "Target project instructions\n").unwrap();
            target
        }
        _ => repo.as_ref().unwrap().root.clone(),
    };
    let target = target.canonicalize().unwrap();
    let client = flow.daemon.connect().await;
    let parent_tree = if matches!(
        checkout,
        ChildCheckout::InheritedWorktree | ChildCheckout::ExplicitProject
    ) {
        let repo = repo.as_ref().unwrap();
        let tree = repo.sandbox.root().join("parent checkout");
        repo.git(&[
            "worktree",
            "add",
            "-qb",
            "parent-check",
            tree.to_str().unwrap(),
        ])
        .await;
        Some(tree.canonicalize().unwrap())
    } else {
        None
    };
    let project = if parent_tree.is_some() {
        client
            .call::<ProjectsOpen>(ProjectsOpenParams {
                app: None,
                cwd: target.display().to_string(),
            })
            .await
            .unwrap()
    } else {
        flow.open_project(&client).await
    };
    let parent = if let Some(tree) = &parent_tree {
        command::<SessionsCreate>(
            &client,
            "create-1",
            json!({
                "projectId": project.id, "harness": "claude", "model": "claude:sonnet-5",
                "runtimeMode": "supervised", "worktreeCwd": tree
            }),
        )
        .await
        .unwrap()
        .session_id
    } else {
        create(&client, "create-1", &project).await
    };
    let mut follower = Follower::new(&client, &parent).await;
    send(&client, "send-1", &parent, "Coordinate the check")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");

    let start = flow.fake.starts()[0].clone();
    let env = &start.env;
    let socket = flow.daemon.data("server/host.sock");
    assert_eq!(env["MINICODE_CLI_ENDPOINT"], socket.display().to_string());
    assert!(!env["MINICODE_CLI_TOKEN"].is_empty());
    let first = env["PATH"].split(':').next().unwrap();
    assert_eq!(Path::new(first), flow.daemon.data("agent-cli"));
    let link = Path::new(first).join("minicode-cli");
    assert_eq!(std::fs::read_link(&link).unwrap(), Path::new(HOST));
    let at = start
        .args
        .iter()
        .position(|arg| arg == "--append-system-prompt")
        .expect("the environment block");
    let block = &start.args[at + 1];
    assert!(
        block.starts_with(&format!(
            "<minicode kind=\"environment\" session=\"{parent}\">\nYou are Minicode session \
             {parent}."
        )),
        "{block}"
    );
    assert!(block.contains("minicode-cli help"), "{block}");
    assert!(!block.to_lowercase().contains("orchestrat"), "{block}");
    let at = start
        .args
        .iter()
        .position(|arg| arg == "--settings")
        .unwrap();
    let settings: Value = serde_json::from_str(&start.args[at + 1]).unwrap();
    assert_eq!(settings["showThinkingSummaries"], true);
    let sockets = &settings["sandbox"]["network"]["allowUnixSockets"];
    if cfg!(target_os = "macos") {
        assert_eq!(*sockets, json!([socket.display().to_string()]));
    } else {
        assert_eq!(*sockets, Value::Null);
    }

    let favorite = json!([{ "harness": "pi", "model": "pi:openai-codex/gpt-6-luna" }]);
    client
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::ModelsFavorites,
            value: favorite.clone(),
        })
        .await
        .unwrap();
    let (help, _) = cli_args(&flow, env, &["help"]).await;
    let result = &help["result"];
    assert_eq!(result["you"]["sessionId"], parent.as_str(), "{help}");
    let commands: Vec<&str> = result["commands"]
        .as_array()
        .expect("the commands")
        .iter()
        .map(|command| command["command"].as_str().unwrap())
        .collect();
    assert!(commands.contains(&"sessions start"), "{help}");
    assert!(commands.contains(&"artifacts write"), "{help}");
    assert!(!commands.contains(&"projects list"), "{help}");
    assert!(
        !commands.iter().any(|name| name.contains("respond")),
        "{help}"
    );
    assert_eq!(result["launch"]["favorites"], favorite, "{help}");
    assert_eq!(result["launch"]["recent"][0]["harness"], "claude", "{help}");
    assert!(
        result["launch"]["harnesses"]
            .as_array()
            .unwrap()
            .contains(&json!("claude")),
        "{help}"
    );
    assert!(
        !help.to_string().to_lowercase().contains("orchestrat"),
        "{help}"
    );
    let (fields, _) = cli_args(&flow, env, &["sessions", "start", "--help"]).await;
    assert!(
        fields["result"]["fields"]["--prompt"].is_string(),
        "{fields}"
    );
    let (unknown, _) = cli(&flow, env, "sessions.respond", json!({}), None).await;
    assert_eq!(unknown["ok"], false, "{unknown}");
    let (refused, ok) = cli(&flow, env, "projects.list", json!({}), None).await;
    assert!(!ok);
    assert_eq!(refused["code"], "forbidden", "{refused}");
    let logs = flow.daemon.data("logs");
    let call = crate::support::logs::wait_in_folder(&logs, "agents.call", |record| {
        record["action"] == "projects.list"
    });
    assert_eq!(
        (&call["code"], &call["session_id"]),
        (&json!("forbidden"), &json!(parent)),
        "{call}"
    );
    assert!(call["duration_ms"].is_u64(), "{call}");
    crate::support::logs::wait_in_folder(&logs, "agents.call", |record| {
        record["action"] == "unknown"
    });
    assert_eq!(refused["data"]["permission"], "operator", "{refused}");
    let (listed, _) = cli(&flow, env, "sessions.list", json!({}), None).await;
    assert_eq!(listed["result"]["sessions"], json!([]));

    for input in [
        json!({"prompt": "Go", "projectCwd": "relative"}),
        json!({"prompt": "Go", "projectCwd": target.join("missing")}),
        json!({"prompt": "Go", "projectCwd": target, "runtimeMode": "full-access"}),
    ] {
        let (refused, ok) = cli(&flow, env, "sessions.start", input, None).await;
        assert!(!ok, "{refused}");
    }
    let mut task = json!({ "prompt": "List the files", "name": "Checker", "mascot": "robot" });
    if matches!(checkout, ChildCheckout::NewWorktree) {
        let (failed, ok) = cli(
            &flow,
            env,
            "sessions.start",
            json!({"prompt":"Use the target checkout","workspaceMode":"worktree"}),
            None,
        )
        .await;
        assert!(
            !ok && failed["error"]
                .as_str()
                .is_some_and(|s| s.contains("--projectCwd") && s.contains(&project.cwd)),
            "{failed}"
        );
        let too_long = cli_refused(
            &flow,
            env,
            "sessions.read",
            json!({"sessionId":parent,"limit":4}),
            None,
            "limit",
        )
        .await;
        let error = too_long["error"].as_str().unwrap();
        assert!(
            error.contains("--before") && error.contains("sessions_read_limit=3, asked for 4"),
            "{too_long}"
        );
    }
    let mut args = vec![
        "sessions",
        "start",
        "--prompt",
        "List the files",
        "--name",
        "Checker",
        "--mascot",
        "robot",
        "--request-id",
        "start-1",
    ];
    if !matches!(
        checkout,
        ChildCheckout::Inherited | ChildCheckout::InheritedWorktree
    ) {
        task["projectCwd"] = json!(target);
        args.extend(["--projectCwd", target.to_str().unwrap()]);
    }
    let mut existing = None;
    if matches!(checkout, ChildCheckout::ExistingWorktree) {
        let (tree, ok) = cli(
            &flow,
            env,
            "worktrees.create",
            json!({
                "projectCwd": target, "branch": "child-check"
            }),
            None,
        )
        .await;
        assert!(ok, "{tree}");
        assert!(
            tree["result"]["next"]
                .as_str()
                .unwrap()
                .contains("--projectCwd"),
            "{tree}"
        );
        existing = Some(tree["result"]["path"].as_str().unwrap().to_owned());
        repo.as_ref()
            .unwrap()
            .git(&["branch", "plain-branch"])
            .await;
        let (again, ok) = cli(
            &flow,
            env,
            "worktrees.create",
            json!({ "projectCwd": target, "branch": "plain-branch" }),
            None,
        )
        .await;
        assert!(!ok);
        assert_eq!(again["code"], "blocked", "{again}");
        assert!(
            again["error"]
                .as_str()
                .unwrap()
                .ends_with("; pass --existing true to use it, or another --branch"),
            "{again}"
        );
        let (outside, ok) = cli(
            &flow,
            env,
            "worktrees.create",
            json!({ "branch": "outside-git" }),
            None,
        )
        .await;
        assert!(!ok);
        assert_eq!(outside["code"], "invalid_input", "{outside}");
        assert!(
            outside["error"]
                .as_str()
                .unwrap()
                .ends_with("; pass --projectCwd <the absolute folder of a Git project>"),
            "{outside}"
        );
    }
    if let Some(path) = &existing {
        task["worktreeCwd"] = json!(path);
        args.extend(["--worktreeCwd", path]);
    }
    if matches!(checkout, ChildCheckout::NewWorktree) {
        task["workspaceMode"] = json!("worktree");
        task["worktreeBase"] = json!("HEAD");
        args.extend(["--workspaceMode", "worktree", "--worktreeBase", "HEAD"]);
    }

    let (started, ok) = cli_args(&flow, env, &args).await;
    assert!(ok, "{started}");
    assert_eq!(started["result"]["name"], "Checker", "{started}");
    assert_eq!(started["result"]["mascot"], "robot", "{started}");
    assert!(
        started["result"]["next"]
            .as_str()
            .unwrap()
            .contains("sessions send --to"),
        "{started}"
    );
    let child = started["result"]["sessionId"].as_str().unwrap().to_owned();
    let (again, _) = cli(&flow, env, "sessions.start", task, Some("start-1")).await;
    assert_eq!(again, started, "a replay answers as the first call did");
    let (conflict, _) = cli(
        &flow,
        env,
        "sessions.start",
        json!({ "prompt": "Something else" }),
        Some("start-1"),
    )
    .await;
    assert_eq!(conflict["code"], "request_conflict", "{conflict}");

    let mut child_follower = Follower::new(&client, &child).await;
    let waiting = child_follower
        .until("the child's approval", |value| {
            pending_approval(value).is_some()
        })
        .await
        .clone();
    assert_eq!(waiting.session.title, "Checker");
    assert_eq!(mascot(&waiting.attributes), Some("robot"));
    assert_eq!(waiting.session.parent_session_id.as_deref(), Some(&*parent));
    assert_eq!(waiting.agent_mode, Some(AgentModeSetting::Off));
    let child_project = client
        .call::<ProjectsOpen>(ProjectsOpenParams {
            app: None,
            cwd: target.display().to_string(),
        })
        .await
        .unwrap();
    assert_eq!(waiting.project_id, child_project.id);
    if matches!(checkout, ChildCheckout::Folder) {
        let elsewhere = flow.daemon.sandbox().root().join("only listed");
        std::fs::create_dir(&elsewhere).unwrap();
        cli(
            &flow,
            env,
            "worktrees.list",
            json!({"projectCwd": elsewhere}),
            None,
        )
        .await;
        let elsewhere = elsewhere.canonicalize().unwrap();
        let projects = client
            .call::<ProjectsList>(ProjectsListParams::default())
            .await
            .unwrap();
        for cwd in [&target, &elsewhere] {
            let project = projects
                .iter()
                .find(|project| Path::new(&project.cwd) == cwd)
                .unwrap_or_else(|| panic!("{cwd:?} in {projects:?}"));
            assert_eq!(
                serde_json::to_value(project).unwrap()["unlisted"],
                true,
                "{project:?}"
            );
        }
        let added = client
            .call::<ProjectsAdd>(ProjectsOpenParams {
                app: None,
                cwd: target.display().to_string(),
            })
            .await
            .unwrap();
        assert_eq!(
            (added.id.as_str(), added.unlisted),
            (child_project.id.as_str(), false)
        );
        assert_eq!(summary(&client, &added, &child).await.id, child);
        cli(
            &flow,
            env,
            "worktrees.list",
            json!({"projectCwd": target}),
            None,
        )
        .await;
        let projects = client
            .call::<ProjectsList>(ProjectsListParams::default())
            .await
            .unwrap();
        assert!(
            projects
                .iter()
                .any(|project| project.id == added.id && !project.unlisted),
            "{projects:?}"
        );
    }
    let child_cwd = Path::new(&waiting.session.cwd);
    assert_eq!(started["result"]["cwd"], waiting.session.cwd);
    let isolated_child = matches!(
        checkout,
        ChildCheckout::NewWorktree
            | ChildCheckout::ExistingWorktree
            | ChildCheckout::InheritedWorktree
    );
    if isolated_child {
        assert_ne!(child_cwd, target);
        if matches!(checkout, ChildCheckout::InheritedWorktree) {
            assert_eq!(child_cwd, parent_tree.as_ref().unwrap());
        }
        assert_eq!(
            std::fs::read_to_string(child_cwd.join("CLAUDE.md")).unwrap(),
            "Target project instructions\n"
        );
        assert!(child_cwd.join(".mcp.json").is_file());
        if let Some(path) = &existing {
            assert_eq!(child_cwd, Path::new(path));
        }
        let (trees, ok) = cli(
            &flow,
            env,
            "worktrees.list",
            json!({"projectCwd": target}),
            None,
        )
        .await;
        assert!(ok, "{trees}");
        assert!(
            trees["result"]["worktrees"]
                .as_array()
                .unwrap()
                .iter()
                .any(|tree| tree["path"] == waiting.session.cwd)
        );
        std::fs::write(child_cwd.join("unfinished.txt"), "Keep this work\n").unwrap();
        let (removed, ok) = cli(
            &flow,
            env,
            "worktrees.remove",
            json!({
                "projectCwd": target, "path": child_cwd
            }),
            None,
        )
        .await;
        assert!(ok, "{removed}");
        assert_eq!(removed["result"]["removed"], false, "{removed}");
        assert!(child_cwd.is_dir());
    } else {
        assert_eq!(child_cwd, target);
    }
    let (described, _) = cli(
        &flow,
        env,
        "sessions.get",
        json!({ "sessionId": child }),
        None,
    )
    .await;
    assert_eq!(
        described["result"]["parentId"],
        parent.as_str(),
        "{described}"
    );
    assert_eq!(
        described["result"]["workState"], "waiting_for_input",
        "{described}"
    );
    assert_eq!(
        described["result"]["workReason"], "pending_approval",
        "{described}"
    );
    let pending = &described["result"]["pending"];
    assert_eq!(pending["kind"], "approval", "{described}");
    assert_eq!(pending["waitingFor"], "user", "{described}");
    assert_eq!(pending.get("requestId"), None, "{described}");
    let (listed, _) = cli(&flow, env, "sessions.list", json!({}), None).await;
    assert_eq!(listed["result"]["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(listed["result"]["sessions"][0]["sessionId"], child.as_str());
    let (foreign, ok) = cli(
        &flow,
        env,
        "sessions.get",
        json!({ "sessionId": parent }),
        None,
    )
    .await;
    assert!(!ok, "{foreign}");
    assert_eq!(foreign["code"], "forbidden", "{foreign}");
    assert_eq!(foreign["data"]["reason"], "not_your_child", "{foreign}");
    let (group, ok) = cli_args(&flow, env, &["help", "sessions"]).await;
    assert!(ok, "{group}");
    assert!(
        group["result"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|command| command["command"] == "sessions stop"
                && command["does"]
                    .as_str()
                    .unwrap()
                    .contains("stop its own children first")),
        "{group}"
    );

    let child_start = flow
        .fake
        .starts()
        .into_iter()
        .find(|start| {
            start
                .args
                .iter()
                .any(|arg| arg.contains(&format!("session=\"{child}\"")))
        })
        .expect("the child's start");
    let child_env = &child_start.env;
    assert!(
        flow.fake.log().iter().any(|record| matches!(record,
            FakeLogRecord::Started { pid, cwd: Some(cwd), .. }
                if *pid == child_start.pid && cwd == &waiting.session.cwd
        )),
        "the child harness must start in its own project context"
    );
    let child_block = child_start
        .args
        .iter()
        .find(|arg| arg.starts_with("<minicode kind=\"environment\""))
        .unwrap();
    assert!(
        child_block.contains(&format!("Session {parent} started you.")),
        "{child_block}"
    );
    let (child_help, _) = cli_args(&flow, child_env, &["help"]).await;
    let child_commands: Vec<&str> = child_help["result"]["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|command| command["command"].as_str().unwrap())
        .collect();
    assert_eq!(
        child_commands,
        crate::flow::OWN_MODE_COMMANDS,
        "{child_help}"
    );
    let (own, _) = cli_args(
        &flow,
        child_env,
        &["sessions", "read", "--sessionId", &child],
    )
    .await;
    assert!(own["result"]["turns"].is_array(), "{own}");
    let (other, _) = cli_args(
        &flow,
        child_env,
        &["sessions", "read", "--sessionId", &parent],
    )
    .await;
    assert_eq!(other["code"], "forbidden", "{other}");
    assert_eq!(other["data"]["reason"], "parent_not_readable", "{other}");
    let (refused, _) = cli_args(&flow, child_env, &["sessions", "list"]).await;
    assert_eq!(refused["code"], "forbidden", "{refused}");
    assert_eq!(refused["data"]["permission"], "start-agents", "{refused}");
    let mut revisions = client
        .subscribe::<ArtifactsRevisionTopic>(ArtifactsRevisionParams {})
        .await
        .unwrap();
    match revisions.next().await {
        minicode_client::Step::Snapshot { data, .. } => assert_eq!(data.revision, 0),
        other => panic!("expected the revision, got {other:?}"),
    }
    let page = flow.daemon.sandbox().root().join("chart.html");
    std::fs::write(&page, "<h1>Chart</h1>").unwrap();
    let page = page.display().to_string();
    let (chart, ok) = cli_args(
        &flow,
        child_env,
        &[
            "artifacts",
            "write",
            "--kind",
            "html",
            "--title",
            "Chart",
            "--body-file",
            &page,
        ],
    )
    .await;
    assert!(ok, "{chart}");
    assert_eq!(chart["result"]["created"], true, "{chart}");
    let chart_id = chart["result"]["id"].as_str().unwrap().to_owned();
    match revisions.next().await {
        minicode_client::Step::Event { data, .. } => assert_eq!(data.revision, 1),
        other => panic!("expected a new revision, got {other:?}"),
    }
    let (report, ok) = cli_args(
        &flow,
        env,
        &["artifacts", "write", "--body", "# Review\n\nAll good."],
    )
    .await;
    assert!(ok, "{report}");
    assert_eq!(report["result"]["title"], "Review", "{report}");
    assert_eq!(report["result"]["kind"], "document", "{report}");
    let (foreign, _) = cli_args(
        &flow,
        env,
        &["artifacts", "write", "--id", &chart_id, "--body", "mine"],
    )
    .await;
    assert_eq!(foreign["code"], "not_found", "{foreign}");
    let (mine, _) = cli_args(&flow, env, &["artifacts", "list"]).await;
    let mine = mine["result"]["artifacts"].as_array().unwrap().clone();
    assert_eq!(mine.len(), 2, "{mine:?}");
    let (read, _) = cli_args(&flow, env, &["artifacts", "read", "--id", &chart_id]).await;
    assert_eq!(read["result"]["body"], "<h1>Chart</h1>", "{read}");
    let (theirs, _) = cli_args(&flow, child_env, &["artifacts", "list"]).await;
    assert_eq!(
        theirs["result"]["artifacts"].as_array().unwrap().len(),
        1,
        "{theirs}"
    );
    let listed = client
        .call::<ArtifactsList>(ArtifactsListParams {
            app: None,
            session_id: parent.clone(),
        })
        .await
        .unwrap();
    let writers: Vec<&str> = listed
        .artifacts
        .iter()
        .map(|artifact| artifact.session_id.as_str())
        .collect();
    assert_eq!(writers.len(), 2, "{listed:?}");
    assert!(writers.contains(&child.as_str()) && writers.contains(&parent.as_str()));
    let got = client
        .call::<ArtifactsGet>(ArtifactIdParams {
            app: None,
            id: chart_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(got.summary.kind, ArtifactKind::Html);
    assert_eq!(got.body, "<h1>Chart</h1>");

    command::<SessionsUpdate>(
        &client,
        "rename-1",
        json!({ "projectId": project.id, "sessionId": parent, "title": "Renamed lead" }),
    )
    .await
    .unwrap();
    let (whoami, _) = cli_args(&flow, env, &["whoami"]).await;
    assert_eq!(whoami["result"]["name"], "Renamed lead", "{whoami}");
    let (child_whoami, _) = cli_args(&flow, child_env, &["whoami"]).await;
    assert_eq!(
        child_whoami["result"]["startedBy"]["name"], "Renamed lead",
        "{child_whoami}"
    );

    release(&flow, "agents.parent_turn");
    reached(&flow, "agents.attention_turn");
    let attention = follower
        .until("the child's approval reaching the parent", |value| {
            agent_blocks(value).len() == 1
        })
        .await;
    let message = &agent_blocks(attention)[0].agent_messages[0];
    assert_eq!(message.kind, AgentMessageKind::Attention);
    assert_eq!(message.status, Some(AgentMessageStatus::Approval));
    assert_eq!((&*message.from, &*message.to), (&*child, &*parent));
    assert!(
        message
            .body
            .starts_with("Waiting for the user to answer an approval"),
        "{}",
        message.body
    );
    assert!(!message.body.contains("sessions."), "{}", message.body);

    let mut watching = client
        .subscribe::<AgentsWatching>(AgentsWatchingParams {
            session_id: parent.clone(),
            app: None,
        })
        .await
        .unwrap();
    let listed: WatchedSessions = match watching.next().await {
        minicode_client::Step::Snapshot { data, .. } => data,
        other => panic!("expected the list, got {other:?}"),
    };
    let [entry] = &listed.sessions[..] else {
        panic!("expected the child alone, got {listed:?}");
    };
    assert_eq!(
        (&*entry.session_id, entry.relation, entry.reports),
        (&*child, WatchRelation::Child, true)
    );
    let row = entry.row.as_ref().expect("the child's row");
    assert_eq!(row.project_id, child_project.id);
    assert_eq!(row.title, "Checker");
    assert_eq!(mascot(&row.attributes), Some("robot"));
    assert_eq!(row.parent_session_id.as_deref(), Some(&*parent));
    assert!(row.needs_input && row.attention.is_some(), "{row:?}");
    let mut active = client
        .subscribe::<AgentsActive>(AgentsActiveParams::default())
        .await
        .unwrap();
    let ActiveSessions { sessions } = match active.next().await {
        minicode_client::Step::Snapshot { data, .. } => data,
        other => panic!("expected the active sessions, got {other:?}"),
    };
    let [waiting_child] = &sessions[..] else {
        panic!("expected the waiting child alone, got {sessions:?}");
    };
    assert_eq!(waiting_child.id, child);
    assert_eq!(waiting_child.row, *row);
    let listed_child = summary(&client, &child_project, &child).await;
    assert!(waiting_child.revision <= listed_child.revision);
    assert!(listed_child.needs_input);
    let answer = json!({ "sessionId": child, "runId": waiting.run_id.clone().unwrap(),
        "requestId": pending_approval(&waiting).unwrap(), "decision": "allow" });
    command::<SessionsApprove>(&client, "approve-1", answer.clone())
        .await
        .unwrap();
    let late = command::<SessionsApprove>(&client, "approve-2", answer).await;
    let Err(CallError::Server(error)) = late else {
        panic!("a second answer must be refused, got {late:?}");
    };
    assert!(
        matches!(
            error.reason.as_deref(),
            Some("already_resolved" | "stale_run")
        ),
        "{error:?}"
    );
    child_follower.until("the child to settle", idle).await;
    loop {
        match watching.next().await {
            minicode_client::Step::Event { data, .. }
                if data.sessions[0]
                    .row
                    .as_ref()
                    .is_some_and(|row| !row.needs_input && row.status == SessionStatus::Idle) =>
            {
                break;
            }
            minicode_client::Step::Event { .. } => {}
            other => panic!("expected the child's row to change, got {other:?}"),
        }
    }
    loop {
        match active.next().await {
            minicode_client::Step::Event { data, .. } if data.sessions.is_empty() => break,
            minicode_client::Step::Event { .. } => {}
            other => panic!("expected the settled child to leave, got {other:?}"),
        }
    }
    release(&flow, "agents.attention_turn");

    let reported = follower
        .until("the child's outcome reaching the parent", |value| {
            idle(value) && agent_blocks(value).len() == 2
        })
        .await;
    let outcome = &agent_blocks(reported)[1].agent_messages[0];
    assert_eq!(outcome.kind, AgentMessageKind::Outcome);
    assert_eq!(outcome.status, Some(AgentMessageStatus::Settled));
    assert_eq!(outcome.from, child);
    assert!(
        outcome.body.contains("Child done: two entries."),
        "{}",
        outcome.body
    );
    let (expired, ok) = cli(&flow, env, "sessions.list", json!({}), None).await;
    assert!(!ok);
    assert_eq!(expired["code"], "unauthorized", "{expired}");

    let listed = summary(&client, &child_project, &child).await;
    assert_eq!(listed.parent_session_id.as_deref(), Some(&*parent));
    assert_eq!(mascot(&listed.attributes), Some("robot"));
    assert_eq!(
        flow.fake.starts().len(),
        2,
        "the parent's process stayed warm through its rename"
    );
    if isolated_child {
        assert_eq!(
            std::fs::read_to_string(child_cwd.join("unfinished.txt")).unwrap(),
            "Keep this work\n"
        );
    }
}

#[test]
fn the_cli_waits_longer_for_a_worktree_call_than_the_slowest_recorded_removal() {
    use minicode_host::agent_cli::patience;
    let slowest = std::time::Duration::from_millis(183_292);
    assert!(patience("worktrees.remove") > slowest);
    assert!(patience("worktrees.create") > slowest);
    assert_eq!(
        patience("sessions.send"),
        std::time::Duration::from_secs(40)
    );
}
