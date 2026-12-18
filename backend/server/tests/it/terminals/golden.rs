use minicode_protocol::terminals::{
    TerminalRef, TerminalResizeParams, TerminalsKill, TerminalsResize,
};

use super::{FEATURES, Shell, answered_output, attach as open, create, exit_event, replay};
use crate::support::golden::{Recorder, assert_golden};

#[tokio::test(flavor = "multi_thread")]
async fn attach() {
    let shell = Shell::new();
    let daemon = shell.start(shell.options());
    let recorder = Recorder::new();
    let root = daemon.sandbox().root().to_owned();
    let shells = shell.path().parent().unwrap().to_owned();
    for (path, name) in [(&root, "<root>"), (&shells, "<shells>")] {
        recorder.alias(&path.display().to_string(), name);
        recorder.alias(&path.canonicalize().unwrap().display().to_string(), name);
    }
    let home = daemon.sandbox().home().to_owned();

    recorder.step("connect");
    let client = daemon
        .connect_admin(FEATURES, Some(recorder.observer()))
        .await;

    recorder.step("create");
    let terminal = create(&client, "terminal-1", &home).await;
    shell.logged("started ", 1).await;

    recorder.step("attach");
    let (snapshot, _, mut first) = open(&client, &terminal, None).await;
    assert_eq!((snapshot.end, snapshot.replay_bytes), (0, 0));

    recorder.step("type");
    first.input(b"echo hello\n", false).await.unwrap();
    assert_eq!(answered_output(&mut first, 1, 0, b"\n").await, b"hello\n");

    recorder.step("detach");
    drop(first);
    recorder
        .wait_for("the detach's end", 1, |frame| frame["t"] == "end")
        .await;

    recorder.step("attach with replay");
    let (snapshot, _, mut second) = open(&client, &terminal, None).await;
    assert_eq!((snapshot.end, snapshot.replay_bytes), (6, 6));
    assert_eq!(replay(&mut second, 6).await, b"hello\n");

    recorder.step("resize");
    client
        .call::<TerminalsResize>(TerminalResizeParams {
            app: None,
            terminal_id: terminal.clone(),
            cols: 101,
            rows: 37,
        })
        .await
        .unwrap();
    second.input(b"size\n", false).await.unwrap();
    assert_eq!(answered_output(&mut second, 1, 6, b"\n").await, b"101x37\n");

    recorder.step("kill");
    client
        .call::<TerminalsKill>(TerminalRef {
            app: None,
            terminal_id: terminal,
        })
        .await
        .unwrap();
    assert_eq!(exit_event(&mut second).await.code, Some(129));

    assert_golden("terminals", "attach_g7", &recorder);
}
