use minicode_client::{CallError, RawRequest, Step};
use minicode_kernel::error::ErrorCode;
use minicode_protocol::EndReason;
use minicode_protocol::backend::{
    BackendReleaseUpdate, BackendReserveUpdate, NoParams, ReserveDeclined, ReserveUpdateParams,
};
use minicode_protocol::terminals::{
    TerminalExit, TerminalKillReason, TerminalRef, TerminalResizeParams, TerminalStatus,
    TerminalTopic, TerminalsKill, TerminalsParams, TerminalsResize, TerminalsStatus,
    TerminalsTopic,
};
use serde_json::json;

use super::{
    FEATURES, Shell, attach, boot, create, create_request, exit_event, output, replay, terminal_id,
    watching,
};
use crate::support::catalogs::StartupCatalogs;
use crate::support::daemon::{TestClient, wait_for_file};
use crate::support::{GONE_WITHIN, alive, gone_within};

const BEFORE_SPAWN: &str = "terminals.create.before_spawn";
const BEFORE_RELEASE: &str = "terminals.exit.before_release";
const BEFORE_RESCUE: &str = "tty.hang_up.before_rescue";

#[tokio::test(flavor = "multi_thread")]
async fn terminal_apps_cannot_read_or_control_each_others_shells() {
    use minicode_protocol::{AppId, ClientKind};
    let shell = Shell::new();
    let daemon = shell.start(shell.options());
    let features = || FEATURES.iter().map(|s| (*s).to_owned()).collect();
    let main = daemon
        .connect_as(ClientKind::Desktop, AppId::MINICODE, features())
        .await;
    let bot = daemon
        .connect_as(ClientKind::Desktop, AppId::new("minibot"), features())
        .await;
    let cli = daemon.connect_admin(FEATURES, None).await;
    let terminal = create(&main, "main-terminal", daemon.sandbox().home()).await;
    shell.logged("started ", 1).await;
    let mut scoped_cli_list = cli
        .subscribe::<TerminalsTopic>(TerminalsParams {
            app: Some(AppId::new("minibot")),
        })
        .await
        .unwrap();
    let Step::Snapshot { data, .. } = scoped_cli_list.next().await else {
        panic!("snapshot");
    };
    assert!(data.terminals.is_empty());
    let mut list = bot
        .subscribe::<TerminalsTopic>(TerminalsParams::default())
        .await
        .unwrap();
    let Step::Snapshot { data, .. } = list.next().await else {
        panic!("snapshot");
    };
    assert!(data.terminals.is_empty(), "another app's shell was listed");
    for (client, app) in [(&bot, None), (&cli, Some("minibot"))] {
        for id in [terminal.as_str(), "no-such-terminal"] {
            let killed = client
                .request(RawRequest {
                    method: "terminals.kill".into(),
                    params: json!({"terminalId":id, "app":app}),
                    command_id: None,
                    env: None,
                })
                .await
                .unwrap();
            assert_eq!(killed["reason"], "unknown_terminal");
        }
        for method in ["terminals.status", "terminals.resize"] {
            let result = client
                .request(RawRequest {
                    method: method.into(),
                    params: json!({"terminalId":terminal, "app":app, "cols":90,"rows":30}),
                    command_id: None,
                    env: None,
                })
                .await;
            let Err(CallError::Server(error)) = result else {
                panic!("{method}: {result:?}");
            };
            assert_eq!(error.code, ErrorCode::NotFound);
        }
        let params = serde_json::from_value(json!({"terminalId":terminal,"app":app})).unwrap();
        let mut refused = client.subscribe::<TerminalTopic>(params).await.unwrap();
        assert!(matches!(
            refused.next().await,
            Step::End {
                reason: EndReason::NotFound,
                ..
            }
        ));
    }
    let (_, _, mut input) = attach(&main, &terminal, None).await;
    input.input(b"echo private\n", false).await.unwrap();
    assert_eq!(output(&mut input, 0, b"private\n").await, b"private\n");
    drop(input);
    let (snapshot, _, mut reattached) = attach(&main, &terminal, None).await;
    assert_eq!(
        replay(&mut reattached, snapshot.replay_bytes).await,
        b"private\n"
    );
    let (_, _, administrator) = attach(&cli, &terminal, None).await;
    administrator.input(b"exit 0\n", false).await.unwrap();
    let mut bot_create = create_request("bot-terminal", daemon.sandbox().home());
    bot_create.params["app"] = json!("minibot");
    let own = terminal_id(&cli.request(bot_create).await.unwrap());
    loop {
        let Step::Event { data, .. } = list.next().await else {
            panic!("list event");
        };
        assert!(data.terminals.iter().all(|item| item.terminal_id == own));
        if !data.terminals.is_empty() {
            break;
        }
    }
    let killed = cli
        .request(RawRequest {
            method: "terminals.kill".into(),
            params: json!({"terminalId":own}),
            command_id: None,
            env: None,
        })
        .await
        .unwrap();
    assert!(killed.get("reason").is_none());
    loop {
        let Step::Event { data, .. } = list.next().await else {
            panic!("list event");
        };
        assert!(data.terminals.iter().all(|item| item.terminal_id == own));
        if data.terminals.is_empty() {
            break;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn create_does_not_hold_the_lane() {
    let shell = Shell::new();
    let mut options = shell.options();
    options
        .env
        .push(("MINICODE_TEST_PAUSE".into(), BEFORE_SPAWN.into()));
    let daemon = shell.start(options);
    let client = daemon.connect_admin(FEATURES, None).await;
    let home = daemon.sandbox().home().to_owned();
    std::fs::write(home.join("note.txt"), b"note").unwrap();
    let pause = daemon.sandbox().root().join("pause");
    let reached = pause.join(format!("{BEFORE_SPAWN}.reached"));
    let release = pause.join(format!("{BEFORE_SPAWN}.release"));

    let client = &client;
    let (first, (copied, second)) = tokio::join!(
        client.request(create_request("terminal-1", &home)),
        async move {
            tokio::task::spawn_blocking(move || wait_for_file(&reached))
                .await
                .unwrap();
            let copied = client
                .request(RawRequest {
                    method: "files.copy".to_owned(),
                    params: json!({
                        "from": home.join("note.txt").display().to_string(),
                        "destParent": home.display().to_string(),
                    }),
                    command_id: Some(minicode_kernel::CommandId("copy-1".to_owned())),
                    env: None,
                })
                .await;
            let (second, ()) =
                tokio::join!(client.request(create_request("terminal-1", &home)), async {
                    std::fs::write(&release, b"").unwrap()
                });
            (copied, second)
        }
    );
    copied.expect("the copy is answered while the create waits");
    let first = terminal_id(&first.unwrap());
    assert_eq!(terminal_id(&second.unwrap()), first);
    shell.logged("started ", 1).await;
    let mut list = client
        .subscribe::<TerminalsTopic>(TerminalsParams::default())
        .await
        .unwrap();
    let Step::Snapshot { data, .. } = list.next().await else {
        panic!("expected the list");
    };
    let ids: Vec<_> = data
        .terminals
        .iter()
        .map(|t| t.terminal_id.clone())
        .collect();
    assert_eq!(ids, [first]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_needs_binary_and_terminal_v1() {
    let shell = Shell::new();
    let daemon = shell.start(shell.options());
    let control = daemon.connect_admin(FEATURES, None).await;
    let terminal = create(&control, "terminal-1", daemon.sandbox().home()).await;
    for features in [&[][..], &["binary"][..], &["terminal-v1"][..]] {
        let client = daemon.connect_admin(features, None).await;
        let mut subscription = client
            .subscribe::<TerminalTopic>(watching(&terminal))
            .await
            .unwrap();
        match subscription.next().await {
            Step::End {
                reason: EndReason::Failed,
                resume_cursor: None,
                ..
            } => {}
            other => panic!("{features:?}: expected end failed, got {other:?}"),
        }
    }
    let mut unknown = control
        .subscribe::<TerminalTopic>(watching("missing"))
        .await
        .unwrap();
    assert!(matches!(
        unknown.next().await,
        Step::End {
            reason: EndReason::NotFound,
            ..
        }
    ));
    let (snapshot, _, _) = attach(&control, &terminal, None).await;
    assert_eq!((snapshot.cols, snapshot.rows), (80, 24));
}

#[tokio::test(flavor = "multi_thread")]
async fn replay_is_filtered_and_live_output_continues_at_the_raw_end() {
    let shell = Shell::new();
    let daemon = shell.start(shell.options());
    let client = daemon.connect_admin(FEATURES, None).await;
    let terminal = create(&client, "terminal-1", daemon.sandbox().home()).await;
    let (snapshot, _, mut live) = attach(&client, &terminal, None).await;
    assert_eq!((snapshot.end, snapshot.replay_bytes), (0, 0));
    shell.logged("started ", 1).await;

    live.input(b"query cpr\n", false).await.unwrap();
    assert_eq!(output(&mut live, 0, b">\n").await, b"<\x1b[6n>\n");
    live.input(b"echo hi\n", false).await.unwrap();
    assert_eq!(output(&mut live, 7, b"hi\n").await, b"hi\n");

    let other = daemon.connect_admin(FEATURES, None).await;
    let (snapshot, cursor, mut late) = attach(&other, &terminal, None).await;
    assert_eq!((snapshot.end, snapshot.replay_bytes), (10, 6));
    assert!(cursor.ends_with(".10"), "{cursor}");
    assert!(!snapshot.truncated);
    assert_eq!(replay(&mut late, 6).await, b"<>\nhi\n");

    live.input(b"echo after\n", false).await.unwrap();
    assert_eq!(output(&mut late, 10, b"after\n").await, b"after\n");
    assert_eq!(output(&mut live, 10, b"after\n").await, b"after\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn keeps_a_pty_alive_after_socket_loss() {
    let shell = Shell::new();
    let daemon = shell.start(shell.options());
    let home = daemon.sandbox().home().to_owned();
    let (terminal, cursor) = {
        let first = daemon.connect_admin(FEATURES, None).await;
        let terminal = create(&first, "terminal-1", &home).await;
        let (_, cursor, mut subscription) = attach(&first, &terminal, None).await;
        shell.logged("started ", 1).await;
        subscription.input(b"echo one\n", false).await.unwrap();
        output(&mut subscription, 0, b"one\n").await;
        (terminal, cursor)
    };
    let pid = shell.pids(1).await[0];
    assert!(alive(pid), "the shell died with its client's socket");

    let second = daemon.connect_admin(FEATURES, None).await;
    {
        let (snapshot, _, mut subscription) = attach(&second, &terminal, None).await;
        assert_eq!((snapshot.end, snapshot.replay_bytes), (4, 4));
        assert_eq!(replay(&mut subscription, 4).await, b"one\n");
        subscription.input(b"echo detached\n", false).await.unwrap();
        output(&mut subscription, 4, b"detached\n").await;
    }

    let boot = boot(&cursor);
    let (snapshot, resumed_at, mut resumed) =
        attach(&second, &terminal, Some(format!("{boot}.4"))).await;
    assert_eq!((snapshot.end, snapshot.replay_bytes), (4, 0));
    assert_eq!(resumed_at, format!("{boot}.4"));
    assert_eq!(output(&mut resumed, 4, b"detached\n").await, b"detached\n");

    let mut stale = second
        .subscribe_from::<TerminalTopic>(watching(&terminal), Some("another-boot.4".to_owned()))
        .await
        .unwrap();
    assert!(matches!(
        stale.next().await,
        Step::End {
            reason: EndReason::Gap,
            resume_cursor: None,
            ..
        }
    ));

    resumed.input(b"flood 4194304\n", false).await.unwrap();
    drop(resumed);
    shell.logged("flood-end 4194304", 1).await;
    let mut dropped = second
        .subscribe_from::<TerminalTopic>(watching(&terminal), Some(format!("{boot}.0")))
        .await
        .unwrap();
    assert!(matches!(
        dropped.next().await,
        Step::End {
            reason: EndReason::Gap,
            resume_cursor: None,
            ..
        }
    ));
    let (snapshot, _, _) = attach(&second, &terminal, None).await;
    assert!(snapshot.truncated);
}

#[tokio::test(flavor = "multi_thread")]
async fn resize_reaches_the_shell_and_status_names_the_foreground_job() {
    let shell = Shell::new();
    let daemon = shell.start(shell.options());
    let client = daemon.connect_admin(FEATURES, None).await;
    let terminal = create(&client, "terminal-1", daemon.sandbox().home()).await;
    let (_, _, mut subscription) = attach(&client, &terminal, None).await;
    shell.logged("started ", 1).await;
    subscription.input(b"size\n", false).await.unwrap();
    assert_eq!(output(&mut subscription, 0, b"\n").await, b"80x24\n");

    let resized = client
        .call::<TerminalsResize>(TerminalResizeParams {
            app: None,
            terminal_id: terminal.clone(),
            cols: 101,
            rows: 37,
        })
        .await
        .unwrap();
    assert_eq!(
        (resized.cols, resized.rows, resized.running),
        (101, 37, true)
    );
    subscription.input(b"size\n", false).await.unwrap();
    assert_eq!(output(&mut subscription, 6, b"\n").await, b"101x37\n");
    let refused = client
        .call::<TerminalsResize>(TerminalResizeParams {
            app: None,
            terminal_id: terminal.clone(),
            cols: 65536,
            rows: 37,
        })
        .await
        .unwrap_err();
    let CallError::Server(refused) = refused else {
        panic!("expected the limit");
    };
    assert_eq!(refused.code, ErrorCode::LimitExceeded);
    assert!(
        refused
            .message
            .ends_with("terminal_cols=65535, asked for 65536")
    );

    let idle = status(&client, &terminal).await;
    assert_eq!((idle.running, idle.foreground_process), (true, None));
    subscription
        .input(b"run cargo build\n", false)
        .await
        .unwrap();
    shell.logged("job ", 1).await;
    let busy = status(&client, &terminal).await;
    assert_eq!(busy.foreground_process.as_deref(), Some("cargo"));

    client
        .call::<TerminalsKill>(TerminalRef {
            app: None,
            terminal_id: terminal.clone(),
        })
        .await
        .unwrap();
    let exit = loop {
        match subscription.next().await {
            Step::Event { data, .. } if data.exit.is_none() && data.input_refused.is_none() => {}
            Step::Event { data, .. } => break data.exit.unwrap(),
            Step::Bytes { .. } => {}
            other => panic!("expected the exit, got {other:?}"),
        }
    };
    assert_eq!(exit.code, Some(129));
    assert!(!status(&client, &terminal).await.running);
}

async fn status(client: &TestClient, terminal: &str) -> TerminalStatus {
    client
        .call::<TerminalsStatus>(TerminalRef {
            app: None,
            terminal_id: terminal.to_owned(),
        })
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn keeps_terminal_work_reserved_through_the_kill_escalation_and_releases_on_exit() {
    let shell = Shell::new();
    let mut options = shell.options();
    options.env.push((
        "MINICODE_TEST_PAUSE".into(),
        format!("{BEFORE_RELEASE},{BEFORE_RESCUE}"),
    ));
    let daemon = shell.start(options);
    let pause = daemon.sandbox().root().join("pause");
    std::fs::create_dir_all(&pause).unwrap();
    std::fs::write(pause.join(format!("{BEFORE_RESCUE}.release")), b"").unwrap();
    let client = daemon.connect_admin(FEATURES, None).await;
    let home = daemon.sandbox().home().to_owned();
    let terminal = create(&client, "terminal-1", &home).await;
    let (_, _, mut subscription) = attach(&client, &terminal, None).await;
    shell.logged("started ", 1).await;
    subscription
        .input(b"ignore-hup-term\n", false)
        .await
        .unwrap();
    shell.logged("ignoring", 1).await;

    let killed = client
        .call::<TerminalsKill>(TerminalRef {
            app: None,
            terminal_id: terminal.clone(),
        })
        .await
        .unwrap();
    assert_eq!(killed.reason, None);
    shell.logged("signal HUP", 1).await;
    shell.logged("signal TERM", 1).await;
    let reached = pause.join(format!("{BEFORE_RELEASE}.reached"));
    tokio::task::spawn_blocking(move || wait_for_file(&reached))
        .await
        .unwrap();
    assert!(
        !pause.join(format!("{BEFORE_RESCUE}.reached")).exists(),
        "the daemon's rescue killed the shell, not the guard's escalation"
    );
    let build = ReserveUpdateParams {
        build_id: "a".repeat(64),
    };
    let declined = client
        .call::<BackendReserveUpdate>(build.clone())
        .await
        .unwrap();
    assert!(!declined.reserved);
    assert_eq!(declined.reason, Some(ReserveDeclined::RunningWork));
    assert_eq!(declined.running.unwrap().kinds.get("terminal"), Some(&1));
    let again = client
        .call::<TerminalsKill>(TerminalRef {
            app: None,
            terminal_id: terminal.clone(),
        })
        .await
        .unwrap();
    assert_eq!(again.reason, Some(TerminalKillReason::AlreadyStopping));
    std::fs::write(pause.join(format!("{BEFORE_RELEASE}.release")), b"").unwrap();

    let exit = exit_event(&mut subscription).await;
    assert_eq!(
        exit,
        TerminalExit {
            code: Some(137),
            signal: None
        }
    );
    let reserved = client.call::<BackendReserveUpdate>(build).await.unwrap();
    assert!(reserved.reserved, "{reserved:?}");
    let refused = client
        .request(create_request("terminal-2", &home))
        .await
        .unwrap_err();
    let CallError::Server(refused) = refused else {
        panic!("expected busy");
    };
    assert_eq!(
        (refused.code, refused.reason.as_deref()),
        (ErrorCode::Busy, Some("update_reserved"))
    );
    client
        .call::<BackendReleaseUpdate>(NoParams {})
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_keeps_an_exited_terminal_until_its_kill() {
    let shell = Shell::new();
    let daemon = shell.start(shell.options());
    let client = daemon.connect_admin(FEATURES, None).await;
    let mut list = client
        .subscribe::<TerminalsTopic>(TerminalsParams::default())
        .await
        .unwrap();
    let Step::Snapshot { data, .. } = list.next().await else {
        panic!("expected the list");
    };
    assert!(data.terminals.is_empty());
    let terminal = create(&client, "terminal-1", daemon.sandbox().home()).await;
    let (_, _, mut subscription) = attach(&client, &terminal, None).await;
    shell.logged("started ", 1).await;
    subscription.input(b"exit 3\n", false).await.unwrap();
    let exit = exit_event(&mut subscription).await;
    assert_eq!(exit.code, Some(3));
    loop {
        let Step::Event { data, .. } = list.next().await else {
            panic!("expected a list event");
        };
        if let [summary] = &data.terminals[..]
            && !summary.running
        {
            assert_eq!(summary.terminal_id, terminal);
            break;
        }
    }
    let killed = client
        .call::<TerminalsKill>(TerminalRef {
            terminal_id: terminal.clone(),
            app: None,
        })
        .await
        .unwrap();
    assert_eq!(killed.reason, None);
    loop {
        let Step::Event { data, .. } = list.next().await else {
            panic!("expected a list event");
        };
        if data.terminals.is_empty() {
            break;
        }
    }
    let unknown = client
        .call::<TerminalsKill>(TerminalRef {
            app: None,
            terminal_id: terminal,
        })
        .await
        .unwrap();
    assert_eq!(unknown.reason, Some(TerminalKillReason::UnknownTerminal));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_daemon_stop_closes_every_shell_and_waits_for_it() {
    let shell = Shell::new();
    let mut daemon = shell.start(shell.options());
    let client = daemon.connect_admin(FEATURES, None).await;
    let home = daemon.sandbox().home().to_owned();
    let first = create(&client, "terminal-1", &home).await;
    create(&client, "terminal-2", &home).await;
    let (_, _, subscription) = attach(&client, &first, None).await;
    let pids = shell.pids(2).await;
    subscription
        .input(b"ignore-hup-term\n", false)
        .await
        .unwrap();
    shell.logged("ignoring", 1).await;
    drop(subscription);
    drop(client);
    daemon.stop();
    for pid in pids {
        assert!(!alive(pid), "shell {pid} outlived the daemon's stop");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn shells_end_with_the_daemon() {
    let shell = Shell::new();
    let mut daemon = shell.start(shell.options());
    let client = daemon.connect_admin(FEATURES, None).await;
    create(&client, "terminal-1", daemon.sandbox().home()).await;
    let pid = shell.pids(1).await[0];
    drop(client);
    daemon.kill9();
    assert!(
        gone_within(pid, GONE_WITHIN),
        "the shell outlived the daemon"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn input_reaches_only_the_subscription_that_sent_it() {
    let shell = Shell::new();
    let daemon = shell.start(shell.options());
    let control = daemon.connect_admin(FEATURES, None).await;
    let home = daemon.sandbox().home().to_owned();
    let mine = create(&control, "terminal-1", &home).await;
    let theirs = create(&control, "terminal-2", &home).await;
    shell.logged("started ", 2).await;
    let a = daemon.connect_admin(FEATURES, None).await;
    let (_, _, mut a_mine) = attach(&a, &mine, None).await;
    let b = daemon.connect_admin(FEATURES, None).await;
    let (_, _, mut b_theirs) = attach(&b, &theirs, None).await;

    b_theirs.input(b"echo from-b\n", false).await.unwrap();
    assert_eq!(output(&mut b_theirs, 0, b"\n").await, b"from-b\n");
    a_mine.input(b"echo from-a\n", false).await.unwrap();
    assert_eq!(output(&mut a_mine, 0, b"\n").await, b"from-a\n");

    let (_, _, mut a_theirs) = attach(&a, &theirs, None).await;
    let _ = replay(&mut a_theirs, 7).await;
    a_theirs.input(b"echo second\n", false).await.unwrap();
    assert_eq!(output(&mut a_theirs, 7, b"\n").await, b"second\n");
    a_mine.input(b"echo still-mine\n", false).await.unwrap();
    assert_eq!(output(&mut a_mine, 7, b"\n").await, b"still-mine\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_shells_last_output_comes_before_its_exit() {
    const WRITTEN: u64 = 256 * 1024;
    let shell = Shell::new();
    let daemon = shell.start(shell.options());
    let client = daemon.connect_admin(FEATURES, None).await;
    let terminal = create(&client, "terminal-1", daemon.sandbox().home()).await;
    let (_, _, mut subscription) = attach(&client, &terminal, None).await;
    shell.logged("started ", 1).await;
    subscription
        .input(format!("flood {WRITTEN}\nexit 5\n").as_bytes(), false)
        .await
        .unwrap();
    let mut read = 0;
    let exit = loop {
        match subscription.next().await {
            Step::Bytes { offset, bytes } => {
                assert_eq!(offset, read, "output skipped or repeated");
                read += bytes.len() as u64;
            }
            Step::Event { data, .. } if data.exit.is_none() && data.input_refused.is_none() => {}
            Step::Event { data, .. } => break data.exit.unwrap(),
            other => panic!("expected output or the exit, got {other:?}"),
        }
    };
    assert_eq!(
        read, WRITTEN,
        "the exit came before the shell's last output"
    );
    assert_eq!(exit.code, Some(5));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_that_keeps_writing_after_the_shell_exits_does_not_hold_the_exit() {
    let shell = Shell::new();
    let catalogs = StartupCatalogs::new_in(shell.sandbox.root());
    let daemon = shell.start(catalogs.options(shell.options()));
    let client = daemon.connect_admin(FEATURES, None).await;
    catalogs.settle(&daemon, &client).await;
    let mut list = client
        .subscribe::<TerminalsTopic>(TerminalsParams::default())
        .await
        .unwrap();
    list.next().await;
    let terminal = create(&client, "terminal-1", daemon.sandbox().home()).await;
    {
        let (_, _, subscription) = attach(&client, &terminal, None).await;
        shell.logged("started ", 1).await;
        subscription.input(b"spew\nexit 6\n", false).await.unwrap();
    }
    let job: u32 = shell.logged("spew ", 1).await[0]
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    loop {
        let Step::Event { data, .. } = list.next().await else {
            panic!("expected a list event");
        };
        if let [summary] = &data.terminals[..]
            && !summary.running
        {
            assert_eq!(summary.terminal_id, terminal);
            break;
        }
    }
    let reserved = client
        .call::<BackendReserveUpdate>(ReserveUpdateParams {
            build_id: "a".repeat(64),
        })
        .await
        .unwrap();
    assert!(reserved.reserved, "{reserved:?}");
    client
        .call::<BackendReleaseUpdate>(NoParams {})
        .await
        .unwrap();
    assert!(
        gone_within(job, GONE_WITHIN),
        "the job kept a terminal whose shell exited"
    );
}
