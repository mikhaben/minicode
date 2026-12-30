use std::sync::Arc;

use minicode_platform::process::LoginEnvironment;

use crate::support::sandbox::Sandbox;
use crate::support::{GONE_WITHIN, alive, fake_exe, gone_within, kill, parse_pids};

struct LoginFixture {
    _sandbox: Sandbox,
    login: Arc<LoginEnvironment>,
    listener: tokio::net::UnixListener,
}

impl LoginFixture {
    fn new() -> Self {
        let sandbox = Sandbox::new();
        let shell = sandbox.root().join("login-shell");
        std::os::unix::fs::symlink(fake_exe(), &shell).unwrap();
        let socket = sandbox.root().join("login.sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let mut env = sandbox.env();
        env.0
            .insert("MINICODE_FAKE_LOGIN_SOCKET".into(), socket.into_os_string());
        let login = Arc::new(LoginEnvironment::new(Some(shell), true).with_inherited(env));
        Self {
            _sandbox: sandbox,
            login,
            listener,
        }
    }

    async fn ready(&self) -> (tokio::net::UnixStream, OwnedPids) {
        use tokio::io::AsyncBufReadExt;
        let (stream, _) = self.listener.accept().await.unwrap();
        let mut stream = tokio::io::BufReader::new(stream);
        let mut line = String::new();
        stream.read_line(&mut line).await.unwrap();
        let (parent, child) = parse_pids(&line);
        let pids = OwnedPids(parent, child);
        assert!(alive(parent), "login parent was not started");
        assert!(alive(child), "login child was not started");
        (stream.into_inner(), pids)
    }
}

struct OwnedPids(u32, u32);
impl Drop for OwnedPids {
    fn drop(&mut self) {
        kill(&[self.0, self.1]);
    }
}

#[tokio::test]
async fn dropping_active_get_stops_the_login_group() {
    let fixture = LoginFixture::new();
    let login = fixture.login.clone();
    let capture = tokio::spawn(async move { login.get().await });
    let (_gate, pids) = fixture.ready().await;
    capture.abort();
    assert!(capture.await.unwrap_err().is_cancelled());
    let parent = pids.0;
    let child = pids.1;
    let gone = tokio::task::spawn_blocking(move || {
        (
            gone_within(parent, GONE_WITHIN),
            gone_within(child, GONE_WITHIN),
        )
    })
    .await
    .unwrap();
    drop(pids);
    assert_eq!(
        gone,
        (true, true),
        "dropped login capture left its group alive"
    );
}

#[tokio::test]
async fn completed_get_reads_the_rust_login_shell_path() {
    use tokio::io::AsyncWriteExt;
    let fixture = LoginFixture::new();
    let login = fixture.login.clone();
    let capture = tokio::spawn(async move { login.get().await });
    let (mut gate, pids) = fixture.ready().await;
    gate.write_all(b"x").await.unwrap();
    let env = capture.await.unwrap();
    let path = env
        .0
        .get(std::ffi::OsStr::new("PATH"))
        .unwrap()
        .to_string_lossy();
    assert!(path.starts_with("/fake/login/bin:"), "{path}");
    assert!(gone_within(pids.0, GONE_WITHIN));
    assert!(gone_within(pids.1, GONE_WITHIN));
}

#[tokio::test]
async fn cancellation_and_drop_of_refresh_stop_the_owned_login_group() {
    use tokio_util::sync::CancellationToken;
    for cancel in [false, true] {
        let fixture = LoginFixture::new();
        let login = fixture.login.clone();
        let token = CancellationToken::new();
        let caller = token.clone();
        let capture = tokio::spawn(async move { login.refresh_cancellable(&caller).await });
        let (_gate, pids) = fixture.ready().await;
        if cancel {
            token.cancel();
            assert!(capture.await.unwrap().is_err());
        } else {
            capture.abort();
            assert!(capture.await.unwrap_err().is_cancelled());
        }
        let parent = pids.0;
        let child = pids.1;
        let gone = tokio::task::spawn_blocking(move || {
            (
                gone_within(parent, GONE_WITHIN),
                gone_within(child, GONE_WITHIN),
            )
        })
        .await
        .unwrap();
        drop(pids);
        assert_eq!(gone, (true, true));
        let login = fixture.login.clone();
        let capture = tokio::spawn(async move { login.get().await });
        let (mut gate, _pids) = fixture.ready().await;
        use tokio::io::AsyncWriteExt;
        gate.write_all(b"x").await.unwrap();
        assert!(
            capture
                .await
                .unwrap()
                .0
                .contains_key(std::ffi::OsStr::new("PATH"))
        );
    }
}

#[tokio::test]
async fn cancelling_a_cache_waiter_does_not_interrupt_the_holder() {
    use std::future::{Future, poll_fn};
    use std::task::Poll;
    use tokio::io::AsyncWriteExt;
    use tokio_util::sync::CancellationToken;
    let fixture = LoginFixture::new();
    let login = fixture.login.clone();
    let capture = tokio::spawn(async move { login.get().await });
    let (mut gate, pids) = fixture.ready().await;
    let token = CancellationToken::new();
    let mut waiter = std::pin::pin!(fixture.login.get_cancellable(&token));
    poll_fn(|cx| match waiter.as_mut().poll(cx) {
        Poll::Pending => Poll::Ready(()),
        Poll::Ready(result) => panic!("cache waiter completed while holder was gated: {result:?}"),
    })
    .await;
    token.cancel();
    assert!(waiter.await.is_err());
    assert!(alive(pids.0));
    assert!(alive(pids.1));
    gate.write_all(b"x").await.unwrap();
    let held = capture.await.unwrap();
    assert_eq!(held, fixture.login.get().await);
}

#[tokio::test]
async fn forced_refresh_bypasses_fresh_cache_and_cancelled_refresh_keeps_it() {
    use tokio::io::AsyncWriteExt;
    use tokio_util::sync::CancellationToken;
    let fixture = LoginFixture::new();
    let login = fixture.login.clone();
    let initial = tokio::spawn(async move { login.get().await });
    let (mut gate, _pids) = fixture.ready().await;
    gate.write_all(b"x").await.unwrap();
    let cached = initial.await.unwrap();
    let login = fixture.login.clone();
    let token = CancellationToken::new();
    let caller = token.clone();
    let refresh = tokio::spawn(async move { login.refresh_cancellable(&caller).await });
    let (_gate, pids) = fixture.ready().await;
    token.cancel();
    assert!(refresh.await.unwrap().is_err());
    assert_eq!(cached, fixture.login.get().await);
    assert!(gone_within(pids.0, GONE_WITHIN));
    assert!(gone_within(pids.1, GONE_WITHIN));
}

#[tokio::test]
async fn command_cancellation_while_guard_startup_is_gated_cleans_the_group() {
    use minicode_kernel::GuardConfig;
    use minicode_platform::process::command::{CommandError, RunOptions, run_command};
    use tokio_util::sync::CancellationToken;
    let fixture = LoginFixture::new();
    let guard = fixture._sandbox.root().join("startup-guard");
    std::os::unix::fs::symlink(fake_exe(), &guard).unwrap();
    let token = CancellationToken::new();
    let mut options = RunOptions {
        input: Some(vec![0; 1024]),
        max_bytes: 1024 * 1024,
        env: fixture.login.inherited().clone(),
        cancel: token.clone(),
        guard: Some(GuardConfig {
            guard_exe: guard,
            admission: None,
        }),
        user_umask: 0o022,
        on_chunk: None,
    };
    let root = fixture._sandbox.root().to_owned();
    let command =
        tokio::spawn(
            async move { run_command(fake_exe().as_os_str(), &root, &[], &mut options).await },
        );
    let (_gate, pids) = fixture.ready().await;
    token.cancel();
    let returned = command.await.unwrap();
    assert!(
        matches!(returned, Err(CommandError::Cancelled)),
        "startup cancellation for guard {} child {} returned {returned:?}",
        pids.0,
        pids.1
    );
    assert!(gone_within(pids.0, GONE_WITHIN));
    assert!(gone_within(pids.1, GONE_WITHIN));
}
