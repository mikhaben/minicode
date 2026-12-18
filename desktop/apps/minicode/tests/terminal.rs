use std::time::{Duration, Instant};

use minicode_connection::minicode_protocol::frames::EndReason;
use minicode_connection::minicode_protocol::terminals::{TerminalExit, TerminalSnapshot};
use minicode_connection::terminal_input::{LossFate, TerminalInputLoss};
use minicode_native::terminal::pty::{Feed, RECONNECTING, Shown};

fn snapshot(replay_bytes: u64, exit: Option<i32>, truncated: bool) -> TerminalSnapshot {
    TerminalSnapshot {
        cols: 80,
        rows: 24,
        truncated,
        exit: exit.map(|code| TerminalExit {
            code: Some(code),
            signal: None,
        }),
        end: 40,
        replay_bytes,
        input: None,
    }
}

#[test]
fn an_exit_during_replay_shows_after_the_replay() {
    let mut feed = Feed::new(false);
    assert_eq!(
        feed.snapshot(&snapshot(5, Some(0), false)),
        [Shown::Clear { truncated: false }],
        "the exit waits for the replay"
    );
    assert_eq!(feed.replay(b"ech"), [Shown::Replayed(b"ech".to_vec())]);
    assert_eq!(
        feed.replay(b"o\n"),
        [Shown::Replayed(b"o\n".to_vec()), Shown::Exit(Some(0))]
    );
    assert!(feed.exited());
}

#[test]
fn an_undelivered_loss_says_the_input_never_reached_the_shell() {
    let mut feed = Feed::new(false);
    assert_eq!(
        feed.lost(TerminalInputLoss {
            fate: LossFate::Undelivered,
            bytes: 3
        }),
        [Shown::Error(
            "3 bytes of input never reached the shell: the terminal is gone.".into()
        )]
    );
    assert!(feed.exited());
}

#[test]
fn an_unknown_loss_says_the_input_may_not_have_reached_the_shell() {
    let mut feed = Feed::new(false);
    assert_eq!(
        feed.lost(TerminalInputLoss {
            fate: LossFate::Unknown,
            bytes: 1
        }),
        [Shown::Error(
            "1 byte of input may not have reached the shell: the terminal lost track of it while disconnected."
                .into()
        )]
    );
    assert!(!feed.exited());
}

#[test]
fn a_remote_terminal_offline_for_a_second_says_reconnecting_and_for_half_a_second_does_not() {
    let start = Instant::now();
    let mut brief = Feed::new(true);
    brief.snapshot(&snapshot(0, None, false));
    assert!(brief.end(EndReason::EnvironmentOffline, start).is_empty());
    brief.snapshot(&snapshot(0, None, false));
    assert!(
        brief.wake(start + Duration::from_millis(1000)).is_empty(),
        "a snapshot within the second cancels the notice"
    );

    let mut long = Feed::new(true);
    long.snapshot(&snapshot(0, None, false));
    long.end(EndReason::EnvironmentOffline, start);
    assert!(long.wake(start + Duration::from_millis(999)).is_empty());
    assert_eq!(
        long.wake(start + Duration::from_millis(1000)),
        [Shown::Notice(RECONNECTING.into())]
    );
    assert!(!long.closed());
}

#[test]
fn a_truncated_first_snapshot_clears_with_the_notice() {
    let mut feed = Feed::new(false);
    assert_eq!(
        feed.snapshot(&snapshot(0, None, true)),
        [Shown::Clear { truncated: true }]
    );
    assert!(
        feed.snapshot(&snapshot(0, None, false)).is_empty(),
        "a later snapshot with nothing to replay keeps the screen"
    );
}

#[test]
fn an_end_names_the_wire_failure_and_not_found_exits() {
    let mut failed = Feed::new(false);
    failed.error("socket reset".into());
    assert_eq!(
        failed.end(EndReason::Failed, Instant::now()),
        [Shown::Error("Terminal ended: socket reset".into())]
    );
    let mut gone = Feed::new(false);
    assert_eq!(
        gone.end(EndReason::NotFound, Instant::now()),
        [Shown::Exit(None)]
    );
    let mut local = Feed::new(false);
    assert_eq!(
        local.end(EndReason::EnvironmentOffline, Instant::now()),
        [Shown::Error("Terminal ended: environment_offline".into())],
        "only a remote terminal waits to reconnect"
    );
}

mod dock {
    use minicode_app_client::rules::workspace_tabs::{
        BackendTerminal, DockSide, FilePaneTab, new_terminal_file,
    };
    use minicode_connection::minicode_protocol::terminals::TerminalSummary;
    use minicode_native::terminal::dock::{running_list_message, running_message};
    use minicode_native::terminal::restore::{
        Live, add_terminal, close_terminal, create_dock, restore_terminals,
    };

    fn bound(id: &str, terminal_id: &str) -> FilePaneTab {
        let mut file = new_terminal_file(id.into(), "/p", None, Some("/p"));
        file.backend_terminal = Some(BackendTerminal {
            terminal_id: terminal_id.into(),
            env: None,
        });
        file
    }

    fn listed(terminal_id: &str, cwd: &str) -> TerminalSummary {
        TerminalSummary {
            terminal_id: terminal_id.into(),
            cwd: cwd.into(),
            shell: "/bin/zsh".into(),
            cols: 80,
            rows: 24,
            running: true,
        }
    }

    fn ids(files: &[FilePaneTab]) -> Vec<&str> {
        files.iter().map(|file| file.id.as_str()).collect()
    }

    #[test]
    fn a_relaunch_reattaches_listed_terminals_closes_gone_ones_and_keeps_unstarted_tabs() {
        let fresh = new_terminal_file("fresh".into(), "/p", None, Some("/p"));
        let dock = add_terminal(
            &add_terminal(
                &create_dock("/p", bound("kept", "t1"), DockSide::Bottom),
                bound("gone", "t9"),
            ),
            fresh,
        );
        let restored = restore_terminals(&[dock], &[listed("t1", "/p")], None, |_| Live::default());
        assert_eq!(restored.docks.len(), 1);
        assert_eq!(ids(&restored.docks[0].pane.files), ["kept", "fresh"]);
        assert_eq!(
            restored.bind,
            [(
                "kept".to_owned(),
                BackendTerminal {
                    terminal_id: "t1".into(),
                    env: None
                }
            )]
        );
        assert_eq!(restored.forget, ["gone"]);
    }

    #[test]
    fn a_running_terminal_no_tab_shows_opens_in_its_projects_dock() {
        let dock = create_dock("/p", bound("kept", "t1"), DockSide::Right);
        let restored = restore_terminals(
            &[dock],
            &[listed("t1", "/p"), listed("t2", "/p/"), listed("t3", "/q")],
            None,
            |_| Live::default(),
        );
        assert_eq!(restored.docks.len(), 2);
        let mine = &restored.docks[0];
        assert_eq!(mine.side, DockSide::Right);
        assert_eq!(mine.pane.files.len(), 2);
        assert_eq!(
            mine.pane.files[1]
                .backend_terminal
                .as_ref()
                .map(|binding| binding.terminal_id.as_str()),
            Some("t2")
        );
        assert_eq!(restored.docks[1].project_path, "/q");
    }

    #[test]
    fn a_pending_create_holds_back_unclaimed_terminals_and_an_unlisted_one_stays() {
        let dock = add_terminal(
            &create_dock("/p", bound("new", "t5"), DockSide::Bottom),
            new_terminal_file("spawning".into(), "/p", None, Some("/p")),
        );
        let restored = restore_terminals(&[dock], &[listed("t7", "/p")], None, |file| Live {
            pending: file.id == "spawning",
            unlisted: file.id == "new",
            ..Live::default()
        });
        assert_eq!(ids(&restored.docks[0].pane.files), ["new", "spawning"]);
        assert!(restored.bind.is_empty() && restored.forget.is_empty());
    }

    #[test]
    fn closing_the_active_terminal_selects_its_neighbour_and_the_last_closes_the_dock() {
        let dock = add_terminal(
            &add_terminal(
                &create_dock("/p", bound("a", "t1"), DockSide::Bottom),
                bound("b", "t2"),
            ),
            bound("c", "t3"),
        );
        let mut middle = dock.clone();
        middle.pane.active_file_id = "b".into();
        let closed = close_terminal(&middle, "b").expect("two terminals remain");
        assert_eq!(closed.pane.active_file_id, "c");
        let last = close_terminal(&closed, "c").expect("one remains");
        assert_eq!(last.pane.active_file_id, "a");
        assert_eq!(ids(&last.pane.files), ["a"]);
        assert!(
            close_terminal(&last, "a").is_none(),
            "closing the last terminal closes the dock"
        );
    }

    #[test]
    fn closing_a_running_terminal_asks_with_reacts_words() {
        assert_eq!(
            running_message("vim", "minicode"),
            "\"vim\" is still running in minicode. Close this terminal anyway?"
        );
        assert_eq!(
            running_list_message(&[
                ("minicode".into(), "vim".into()),
                ("minicode 2".into(), "npm".into())
            ]),
            "These terminals are still running:\n• minicode (vim)\n• minicode 2 (npm)\n\nClose them anyway?"
        );
    }
}
