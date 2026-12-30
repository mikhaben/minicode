use std::path::PathBuf;

use minicode_platform::process::CommandSpec;
use tokio::io::AsyncReadExt;

use crate::support::sandbox::Sandbox;

#[tokio::test]
async fn the_guard_gives_the_harness_the_users_umask_and_hides_its_carrier() {
    let sandbox = Sandbox::new();
    let mut env = sandbox.env();
    env.0.insert("MINICODE_HARNESS_UMASK".into(), "27".into());
    let spec = CommandSpec {
        program: PathBuf::from("/bin/sh"),
        args: vec![
            "-c".into(),
            "umask; printf '%s\\n' \"${MINICODE_HARNESS_UMASK-unset}\"".into(),
        ],
        cwd: sandbox.root().to_owned(),
        env,
    };
    let guard = crate::support::guard();
    let mut child =
        minicode_platform::process::spawn(spec, &guard).expect("spawn through the guard");
    let mut out = String::new();
    child
        .stdout
        .read_to_string(&mut out)
        .await
        .expect("read stdout");
    let exit = child.wait().await;
    assert_eq!(exit.code, Some(0), "{exit:?}");
    assert_eq!(out, "0027\nunset\n");
}

#[tokio::test]
async fn the_recorded_user_umask_reaches_every_guarded_spawn() {
    minicode_platform::process::enter_private_umask(Some("27"));
    let sandbox = Sandbox::new();
    let spec = CommandSpec {
        program: PathBuf::from("/bin/sh"),
        args: vec!["-c".into(), "umask".into()],
        cwd: sandbox.root().to_owned(),
        env: sandbox.env(),
    };
    let guard = crate::support::guard();
    let mut child =
        minicode_platform::process::spawn(spec, &guard).expect("spawn through the guard");
    let mut out = String::new();
    child
        .stdout
        .read_to_string(&mut out)
        .await
        .expect("read stdout");
    assert_eq!(child.wait().await.code, Some(0));
    assert_eq!(out, "0027\n");
}
