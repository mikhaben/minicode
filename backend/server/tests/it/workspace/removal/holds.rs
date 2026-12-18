use super::*;

const PROBE: &str = "MINICODE_REMOVAL_PROBE";

fn held_turn() -> Vec<ScriptStep> {
    vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Interrupt,
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
    ]
}

#[tokio::test]
async fn terminals_and_running_turns_hold_even_with_force_and_kept_sessions() {
    let removal = Removal::with(ScriptedHarness::new(held_turn())).await;
    let tree = removal.create("feature").await;
    let terminals = Arc::clone(&removal.terminals);
    terminals.0.lock().unwrap().push("pty".to_owned());
    let session = session_in(&removal, &tree).await;
    assert_eq!(
        reason(&removal.remove(&tree, true, true).await),
        Some(RemovalReason::Terminals)
    );
    terminals.0.lock().unwrap().clear();

    let holding = removal
        .service
        .path_lifecycle()
        .reserve_removal(&tree)
        .unwrap();
    let blocked = removal
        .engine
        .send(&session, "blocked", "work")
        .await
        .unwrap_err();
    assert_eq!(blocked.code, ErrorCode::Busy);
    assert!(
        removal
            .engine
            .fixture
            .rows("SELECT command_id FROM receipts WHERE command_id = 'blocked'")
            .await
            .is_empty()
    );
    drop(holding);

    removal.engine.send(&session, "run", "work").await.unwrap();
    let running = removal
        .engine
        .until(&session, "the turn runs", |value| {
            value.status == SessionStatus::Running
        })
        .await;
    assert_eq!(
        reason(&removal.remove(&tree, true, true).await),
        Some(RemovalReason::LiveProvider)
    );
    let closed = |calls: &[Call]| {
        calls
            .iter()
            .any(|call| matches!(call, Call::Close { .. } | Call::Park { .. }))
    };
    assert!(!closed(&removal.engine.harness.calls()));

    let cancel = json!({ "sessionId": session, "runId": running.run_id.unwrap() });
    removal
        .engine
        .command(SessionsCancel::NAME, "stop", cancel)
        .await
        .unwrap();
    removal
        .engine
        .until(&session, "the turn ends", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    let removed = removal.remove(&tree, true, true).await;
    assert!(removed.removed, "{removed:?}");
    assert_eq!(removed.session_ids, Some(vec![session.clone()]));
    assert!(closed(&removal.engine.harness.calls()));
    assert!(
        removal
            .engine
            .core()
            .providers_in_path(&tree)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(!tree.exists());
}

#[tokio::test]
async fn the_dialog_check_leaves_sessions_and_processes_to_the_removal() {
    let turn = vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Completed,
        }),
    ];
    let removal = Removal::with(ScriptedHarness::new(turn)).await;
    let tree = removal.create("feature").await;
    let session = session_in(&removal, &tree).await;
    removal.engine.send(&session, "run", "work").await.unwrap();
    removal
        .engine
        .until(&session, "the turn ends", |value| {
            value.status == SessionStatus::Idle && value.run_id.is_some()
        })
        .await;
    for force in [false, true] {
        assert_eq!(removal.check(&tree, force).await, (true, None));
    }
    assert_eq!(
        reason(&removal.remove(&tree, false, false).await),
        Some(RemovalReason::LiveProvider)
    );
}

#[tokio::test]
async fn git_failure_restores_journaled_sessions_and_keeps_the_folder() {
    if std::env::var_os(PROBE).is_none() {
        return pause::run_alone(
            module_path!(),
            PROBE,
            "git_failure_restores_journaled_sessions_and_keeps_the_folder",
            AFTER_JOURNAL,
        );
    }
    let removal = Arc::new(Removal::new().await);
    let tree = removal.create("feature").await;
    let original = removal.save(&tree, "direct", false, None).await;
    let removing = tokio::spawn({
        let (removal, tree) = (Arc::clone(&removal), tree.clone());
        async move { removal.remove(&tree, false, true).await }
    });
    reached(AFTER_JOURNAL).await;
    let moved = removal.engine.fixture.find("direct").await.unwrap();
    assert!(moved.session.worktree_removed);
    std::fs::write(tree.join("late"), "after the preflight").unwrap();
    release(AFTER_JOURNAL);
    let refused = removing.await.unwrap();
    assert_eq!(reason(&refused), Some(RemovalReason::GitRefused));
    assert!(tree.join("late").exists());
    let value = removal.engine.fixture.find("direct").await.unwrap();
    assert_eq!(place(&value), place(&original));
    assert_eq!(removal.journals().await, 0);
}

fn answering(
    desktop: TestClient,
    reply: impl Fn(&[String]) -> ClientReply + Send + 'static,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut requests = desktop
            .subscribe::<ClientRequestsTopic>(NoParams {})
            .await
            .unwrap();
        loop {
            let data = match requests.next().await {
                Step::Snapshot { data, .. } | Step::Event { data, .. } => data,
                Step::Bytes { .. } | Step::Replay { .. } | Step::End { .. } => return,
            };
            for request in data.requests {
                let paths: Vec<String> =
                    serde_json::from_value(request.params["paths"].clone()).unwrap();
                let _ = desktop
                    .call::<ClientRespond>(ClientRespondParams {
                        request_id: request.request_id,
                        reply: reply(&paths),
                    })
                    .await;
            }
        }
    })
}

fn removal_of(project_id: &str, path: &str, force: bool) -> WorktreesRemoveParams {
    WorktreesRemoveParams {
        project_id: project_id.to_owned(),
        path: path.to_owned(),
        force: Some(force),
        ..Default::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shell_in_the_worktree_holds_its_removal_until_it_exits() {
    let repo = Repository::new().await;
    repo.write("file", "initial\n");
    repo.commit_all("initial").await;
    let shell = Shell::new();
    let (daemon, client, project, tree) =
        daemon_with_worktree_in(&repo, shell.options().env, Some(&shell)).await;
    let terminals = daemon.connect_with(FEATURES, None).await;
    let terminal = create_terminal(&terminals, "terminal-1", Path::new(&tree)).await;
    shell.logged("started ", 1).await;

    let params = forced_keeping(project, &tree);
    let refused = client
        .call::<WorktreesRemove>(params.clone())
        .await
        .unwrap();
    assert_eq!(reason(&refused), Some(RemovalReason::Terminals));
    assert!(
        refused.detail.as_deref().unwrap().contains(&terminal),
        "{refused:?}"
    );
    assert!(Path::new(&tree).exists());

    end_shell(&terminals, &terminal).await;
    let removed = client.call::<WorktreesRemove>(params).await.unwrap();
    assert!(removed.removed, "{removed:?}");
    assert!(!Path::new(&tree).exists());
}

const AFTER_SPAWN: &str = "terminals.create.after_spawn";

struct HeldCreate {
    release: PathBuf,
    shell: Option<u32>,
}

impl Drop for HeldCreate {
    fn drop(&mut self) {
        let _ = std::fs::write(&self.release, b"");
        if let Some(shell) = self.shell {
            crate::support::kill(&[shell]);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shell_started_but_not_yet_listed_holds_its_removal() {
    let repo = Repository::new().await;
    repo.write("file", "initial\n");
    repo.commit_all("initial").await;
    let shell = Shell::new();
    let mut env = shell.options().env;
    env.push(("MINICODE_TEST_PAUSE".to_owned(), AFTER_SPAWN.to_owned()));
    let (daemon, client, project, tree) = daemon_with_worktree_in(&repo, env, Some(&shell)).await;
    let pause = daemon.sandbox().root().join("pause");
    let terminals = daemon.connect_with(FEATURES, None).await;
    let mut creating = terminals
        .request(create_request("terminal-1", Path::new(&tree)))
        .boxed();
    assert!(futures::poll!(&mut creating).is_pending());
    let reached = pause.join(format!("{AFTER_SPAWN}.reached"));
    tokio::task::spawn_blocking(move || wait_for_file(&reached))
        .await
        .unwrap();
    let mut held = HeldCreate {
        release: pause.join(format!("{AFTER_SPAWN}.release")),
        shell: Some(shell.pids(1).await[0]),
    };

    let params = forced_keeping(project, &tree);
    let refused = client
        .call::<WorktreesRemove>(params.clone())
        .await
        .unwrap();
    assert!(
        matches!(
            reason(&refused),
            Some(RemovalReason::Busy | RemovalReason::Terminals)
        ),
        "{refused:?}"
    );
    assert!(Path::new(&tree).exists());

    std::fs::write(&held.release, b"").unwrap();
    let terminal = terminal_id(&creating.await.unwrap());
    end_shell(&terminals, &terminal).await;
    held.shell = None;
    drop(held);
    let removed = client.call::<WorktreesRemove>(params).await.unwrap();
    assert!(removed.removed, "{removed:?}");
    assert!(!Path::new(&tree).exists());
}

fn forced_keeping(project_id: String, tree: &str) -> WorktreesRemoveParams {
    WorktreesRemoveParams {
        project_id,
        path: tree.to_owned(),
        force: Some(true),
        keep_sessions: Some(true),
        ..Default::default()
    }
}

async fn end_shell(terminals: &TestClient, terminal: &str) {
    let (_, _, mut subscription) = attach(terminals, terminal, None).await;
    terminals
        .call::<TerminalsKill>(TerminalRef {
            app: None,
            terminal_id: terminal.to_owned(),
        })
        .await
        .unwrap();
    let exit = loop {
        match subscription.next().await {
            Step::Event { data, .. } => {
                if let Some(exit) = data.exit {
                    break exit;
                }
            }
            Step::Bytes { .. } | Step::Replay { .. } => {}
            other => panic!("expected the exit, got {other:?}"),
        }
    };
    assert_eq!(exit.code, Some(129), "the hangup didn't end the shell");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_attached_desktops_editors_hold_a_removal() {
    let repo = Repository::new().await;
    repo.write("file", "initial\n");
    repo.commit_all("initial").await;
    let (daemon, client, project, tree) = daemon_with_worktree(&repo, Vec::new()).await;

    let outside = daemon.connect_desktop(None).await;
    let main = text(&repo.root);
    let answering_outside = answering(outside, move |_| {
        ClientReply::Result(json!({ "blockers": [{ "kind": "editor", "path": main }] }))
    });
    let inside = daemon.connect_desktop(None).await;
    let file = format!("{tree}/file");
    let answering_inside = answering(inside, move |paths| {
        let blockers = if paths.is_empty() {
            json!([])
        } else {
            json!([{ "kind": "editor", "path": file, "detail": "Open editor" }])
        };
        ClientReply::Result(json!({ "blockers": blockers }))
    });
    let refused = client
        .call::<WorktreesRemove>(removal_of(&project, &tree, true))
        .await
        .unwrap();
    assert_eq!(
        (refused.reason, refused.detail.as_deref()),
        (
            Some(RemovalReason::OpenEditors),
            Some("Close the editors open in this worktree: Open editor")
        )
    );
    assert!(Path::new(&tree).exists());
    answering_inside.abort();
    answering_outside.abort();
    drop(client);
    drop(daemon);

    let repo = Repository::new().await;
    repo.write("file", "initial\n");
    repo.commit_all("initial").await;
    let (daemon, client, project, tree) = daemon_with_worktree(&repo, Vec::new()).await;
    let failing = daemon.connect_desktop(None).await;
    let answering_failure = answering(failing, |_| {
        ClientReply::Error(minicode_kernel::error::BackendError::new(
            ErrorCode::Unavailable,
            "no window to ask",
        ))
    });
    let refused = client
        .call::<WorktreesRemove>(removal_of(&project, &tree, true))
        .await
        .unwrap();
    assert_eq!(refused.reason, Some(RemovalReason::PreflightTimeout));
    assert!(
        refused
            .detail
            .as_deref()
            .unwrap()
            .contains("no window to ask"),
        "{refused:?}"
    );
    assert!(Path::new(&tree).exists());
    answering_failure.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_desktop_without_the_editor_duty_is_not_asked() {
    let repo = Repository::new().await;
    repo.write("file", "initial\n");
    repo.commit_all("initial").await;
    let (daemon, client, project, tree) = daemon_with_worktree(&repo, Vec::new()).await;
    let bare = daemon
        .connect_as(ClientKind::Desktop, AppId::MINICODE, Vec::new())
        .await;
    let mut requests = bare
        .subscribe::<ClientRequestsTopic>(NoParams {})
        .await
        .unwrap();
    let Step::Snapshot { data, .. } = requests.next().await else {
        panic!("the requests topic opened with something else");
    };
    assert!(data.requests.is_empty());
    let removed = client
        .call::<WorktreesRemove>(removal_of(&project, &tree, true))
        .await
        .unwrap();
    assert!(removed.removed, "{removed:?}");
    assert!(!Path::new(&tree).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_removal_asks_the_local_editor_through_the_bridge() {
    let repo = Repository::new().await;
    repo.write("file", "initial\n");
    repo.commit_all("initial").await;
    let (remote, client, project, first) = daemon_with_worktree(&repo, Vec::new()).await;
    let second = client
        .call::<WorktreesCreate>(WorktreesCreateParams {
            project_id: project.clone(),
            branch: "second".to_owned(),
            ..Default::default()
        })
        .await
        .unwrap()
        .worktree
        .path;
    let remote_env = client.welcome().environment_id.clone();
    let (_tools, local) = crate::remote::gateway::bridged_to(&remote, &remote_env);
    let keeper = local
        .connect_as(ClientKind::Desktop, AppId::MINICODE, Vec::new())
        .await;
    crate::remote::gateway::until_connected(&keeper).await;

    let removed = client
        .call::<WorktreesRemove>(removal_of(&project, &first, true))
        .await
        .unwrap();
    assert!(removed.removed, "{removed:?}");

    let editor = local.connect_desktop(None).await;
    let answering_editor = answering(editor, |paths| {
        let blockers = paths
            .iter()
            .map(|path| json!({ "kind": "editor", "path": format!("{path}/file") }))
            .collect::<Vec<_>>();
        ClientReply::Result(json!({ "blockers": blockers }))
    });
    let refused = client
        .call::<WorktreesRemove>(removal_of(&project, &second, true))
        .await
        .unwrap();
    assert_eq!(
        refused.reason,
        Some(RemovalReason::OpenEditors),
        "{refused:?}"
    );
    assert!(Path::new(&second).exists());
    answering_editor.abort();
    drop(keeper);
}

#[tokio::test]
async fn a_process_working_in_the_worktree_holds_its_removal() {
    let removal = Removal::new().await;
    let tree = removal.create("busy").await;
    let started = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg("cd \"$1\" && { /bin/sleep 60 </dev/null >/dev/null 2>&1 & echo $!; }")
        .arg("sh")
        .arg(&tree)
        .output()
        .unwrap();
    let pid: i32 = String::from_utf8_lossy(&started.stdout)
        .trim()
        .parse()
        .unwrap();

    let refused = removal.remove(&tree, false, false).await;
    assert_eq!(reason(&refused), Some(RemovalReason::Processes));
    let detail = refused.detail.clone().unwrap();
    assert!(detail.contains(&format!("{pid} (sleep)")), "{detail}");
    assert!(tree.is_dir());

    std::process::Command::new("/bin/kill")
        .args(["-9", &pid.to_string()])
        .status()
        .unwrap();
    let gone = (0..200).any(|_| {
        let alive = std::process::Command::new("/bin/kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success();
        if alive {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        !alive
    });
    assert!(gone, "process {pid} still runs");
    let removed = removal.remove(&tree, false, false).await;
    assert!(removed.removed, "{removed:?}");
}
