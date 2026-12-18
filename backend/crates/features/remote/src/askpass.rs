use minicode_kernel::LogCause;
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use subtle::ConstantTimeEq;
use tokio_util::sync::CancellationToken;

use minicode_client::{Client, ClientOptions, Endpoint};
use minicode_kernel::ClientId;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::fs::{check_private, create_private_executable, ensure_private_dir};
use minicode_platform::service::shell_quote;
use minicode_protocol::ClientKind;
use minicode_protocol::remote::{
    PromptKind, SshAnswer, SshAskpass, SshAskpassParams, SshPrompt, SshPromptParams,
};
use minicode_runtime::ClientRequests;

pub(crate) const PROMPT_WITHIN: Duration = Duration::from_secs(120);

const HELPER_CONNECT_WITHIN: Duration = Duration::from_secs(3);
const HELPER_ANSWER_WITHIN: Duration = Duration::from_secs(130);

pub(crate) const SOCKET_ENV: &str = "MINICODE_SSH_ASKPASS_SOCKET";
pub(crate) const TOKEN_ENV: &str = "MINICODE_SSH_ASKPASS_TOKEN";

pub(crate) const ENV_PREFIX: &str = "MINICODE_SSH_ASKPASS_";

pub const HELPER_ARG: &str = "--ssh-askpass";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PromptRoute {
    pub job_id: String,
    pub client: ClientId,
    pub connection: u64,
    pub machine_id: Option<String>,
}

#[derive(Clone)]
pub struct Askpass {
    inner: Arc<Inner>,
}

struct Inner {
    run_dir: PathBuf,
    exe: PathBuf,
    socket: PathBuf,
    next: AtomicU64,
    runs: Mutex<HashMap<u64, Entry>>,
}

pub(crate) enum Answers {
    Client(PromptRoute),
    Held(Password),
}

struct Entry {
    token: Secret,
    answers: Answers,
    spent: bool,
    revoked: CancellationToken,
    failure: Arc<Mutex<Option<BackendError>>>,
    accepted: Arc<Mutex<Option<Password>>>,
}

#[derive(Clone)]
pub(crate) struct Password {
    prompt: String,
    text: String,
}

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Password(<redacted>)")
    }
}

#[cfg(test)]
impl Password {
    pub(crate) fn new(prompt: &str, text: &str) -> Password {
        Password {
            prompt: prompt.to_owned(),
            text: text.to_owned(),
        }
    }
}

#[derive(Clone)]
struct Secret(String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

impl Secret {
    fn generate() -> Secret {
        Secret(URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>()))
    }

    fn matches(&self, presented: &str) -> bool {
        bool::from(self.0.as_bytes().ct_eq(presented.as_bytes()))
    }
}

impl Askpass {
    pub fn new(data_dir: &Path, exe: PathBuf, socket: PathBuf) -> Askpass {
        Askpass {
            inner: Arc::new(Inner {
                run_dir: data_dir.join("run"),
                exe,
                socket,
                next: AtomicU64::new(1),
                runs: Mutex::new(HashMap::new()),
            }),
        }
    }

    pub(crate) fn run_dir(&self) -> &Path {
        &self.inner.run_dir
    }

    fn runs(&self) -> MutexGuard<'_, HashMap<u64, Entry>> {
        self.inner
            .runs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn register(&self, answers: Answers) -> Result<AskpassRun, BackendError> {
        let unusable = |message: String| {
            BackendError::new(ErrorCode::Unavailable, message).with_reason("askpass_unusable")
        };
        let run_dir = &self.inner.run_dir;
        ensure_private_dir(run_dir)
            .map_err(|error| unusable(format!("cannot create {}: {error}", run_dir.display())))?;
        check_private(run_dir).map_err(|error| unusable(error.to_string()))?;
        let dir = run_dir.join(format!("askpass-{}", uuid::Uuid::new_v4()));
        ensure_private_dir(&dir)
            .map_err(|error| unusable(format!("cannot create {}: {error}", dir.display())))?;
        let launcher = dir.join("askpass");
        let script = format!(
            "#!/bin/sh\nexec {} {HELPER_ARG} \"$@\"\n",
            shell_quote(&self.inner.exe.to_string_lossy())
        );
        let written = create_private_executable(&launcher).and_then(|mut file| {
            file.write_all(script.as_bytes())?;
            file.sync_all()
        });
        if let Err(error) = written {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(unusable(format!(
                "cannot write {}: {error}",
                launcher.display()
            )));
        }
        let id = self.inner.next.fetch_add(1, Ordering::Relaxed);
        let token = Secret::generate();
        let revoked = CancellationToken::new();
        let failure = Arc::new(Mutex::new(None));
        let accepted = Arc::new(Mutex::new(None));
        self.runs().insert(
            id,
            Entry {
                token: token.clone(),
                answers,
                spent: false,
                revoked: revoked.clone(),
                failure: Arc::clone(&failure),
                accepted: Arc::clone(&accepted),
            },
        );
        Ok(AskpassRun {
            askpass: self.clone(),
            id,
            dir,
            launcher,
            token,
            revoked,
            failure,
            accepted,
            removed: false,
        })
    }

    pub(crate) async fn answer(
        &self,
        requests: &ClientRequests,
        params: SshAskpassParams,
        cancel: &CancellationToken,
    ) -> Result<SshAnswer, BackendError> {
        let kind = prompt_kind(&params.prompt, params.confirm);
        let (route, revoked, failure, accepted) = {
            let mut runs = self.runs();
            let Some(entry) = runs
                .values_mut()
                .find(|entry| entry.token.matches(&params.token))
            else {
                return Err(BackendError::new(
                    ErrorCode::Forbidden,
                    "this SSH prompt's token belongs to no running SSH connection",
                )
                .with_reason("askpass_token"));
            };
            match &entry.answers {
                Answers::Held(password) => {
                    if entry.spent
                        || kind != PromptKind::Password
                        || params.prompt != password.prompt
                    {
                        return Err(BackendError::new(
                            ErrorCode::InteractionRequired,
                            "the automatic connection answers only the password the machine \
                             accepted at its setup",
                        )
                        .with_reason("prompt_unanswered"));
                    }
                    entry.spent = true;
                    return Ok(SshAnswer {
                        answer: password.text.clone(),
                    });
                }
                Answers::Client(route) => (
                    route.clone(),
                    entry.revoked.clone(),
                    Arc::clone(&entry.failure),
                    Arc::clone(&entry.accepted),
                ),
            }
        };
        if let Some(first) = failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            return Err(first);
        }
        let prompt = params.prompt.clone();
        let asked = requests.ask_bound::<SshPrompt>(
            route.client.clone(),
            route.connection,
            SshPromptParams {
                job_id: route.job_id.clone(),
                kind,
                text: params.prompt,
                machine_id: route.machine_id.clone(),
                relay: None,
            },
            PROMPT_WITHIN,
        );
        let answered = tokio::select! {
            biased;
            () = cancel.cancelled() => {
                return Err(BackendError::new(
                    ErrorCode::Cancelled,
                    "the SSH prompt ended before it was answered",
                ));
            }
            () = revoked.cancelled() => {
                return Err(BackendError::new(
                    ErrorCode::Cancelled,
                    "the SSH connection ended before its prompt was answered",
                ));
            }
            answered = asked => answered,
        };
        match answered {
            Ok(answer) => {
                if kind == PromptKind::Password {
                    *accepted.lock().unwrap_or_else(PoisonError::into_inner) = Some(Password {
                        prompt,
                        text: answer.answer.clone(),
                    });
                }
                Ok(answer)
            }
            Err(error) => {
                let error = if error.code == ErrorCode::Timeout {
                    BackendError::new(
                        ErrorCode::InteractionRequired,
                        format!(
                            "no answer to the SSH prompt; timeout_ms={}",
                            PROMPT_WITHIN.as_millis()
                        ),
                    )
                    .with_reason("prompt_expired")
                } else {
                    error
                };
                let mut first = failure.lock().unwrap_or_else(PoisonError::into_inner);
                Err(first.get_or_insert(error).clone())
            }
        }
    }
}

pub(crate) struct AskpassRun {
    askpass: Askpass,
    id: u64,
    dir: PathBuf,
    launcher: PathBuf,
    token: Secret,
    revoked: CancellationToken,
    failure: Arc<Mutex<Option<BackendError>>>,
    accepted: Arc<Mutex<Option<Password>>>,
    removed: bool,
}

impl AskpassRun {
    pub(crate) fn environment(&self) -> Vec<(OsString, OsString)> {
        vec![
            ("SSH_ASKPASS".into(), self.launcher.clone().into_os_string()),
            ("SSH_ASKPASS_REQUIRE".into(), "force".into()),
            ("DISPLAY".into(), "minicode:0".into()),
            (
                SOCKET_ENV.into(),
                self.askpass.inner.socket.clone().into_os_string(),
            ),
            (TOKEN_ENV.into(), self.token.0.clone().into()),
        ]
    }

    pub(crate) fn revoke(&self) {
        self.revoked.cancel();
        self.askpass.runs().remove(&self.id);
    }

    pub(crate) fn failure(&self) -> Option<BackendError> {
        self.failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn accepted(&self) -> Option<Password> {
        self.accepted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    pub(crate) fn remove_files(&mut self) {
        self.revoke();
        if !self.removed {
            self.removed = true;
            if let Err(error) = std::fs::remove_dir_all(&self.dir)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "remote.askpass_cleanup",
                    subsystem = "remote",
                    outcome = "error",
                    "cannot remove {}: {error}",
                    self.dir.display()
                );
            }
        }
    }
}

impl Drop for AskpassRun {
    fn drop(&mut self) {
        self.remove_files();
    }
}

fn prompt_kind(text: &str, confirm: bool) -> PromptKind {
    let lower = text.to_lowercase();
    if confirm || text.contains("(yes/no") {
        PromptKind::HostKey
    } else if lower.contains("passphrase") {
        PromptKind::Passphrase
    } else if lower.contains("password") {
        PromptKind::Password
    } else {
        PromptKind::Other
    }
}

fn confirmation(prompt: &str, hint: Option<&str>) -> bool {
    hint == Some("confirm")
        || prompt.contains("(yes/no)")
        || prompt.contains("(yes/no/[fingerprint])")
}

pub fn run_helper(args: &[OsString]) -> ExitCode {
    let prompt = args
        .first()
        .map(|prompt| prompt.to_string_lossy().into_owned())
        .unwrap_or_else(|| "SSH authentication".to_owned());
    let hint = std::env::var("SSH_ASKPASS_PROMPT").ok();
    let confirm = confirmation(&prompt, hint.as_deref());
    let (Some(socket), Ok(token)) = (std::env::var_os(SOCKET_ENV), std::env::var(TOKEN_ENV)) else {
        return ExitCode::FAILURE;
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return ExitCode::FAILURE;
    };
    let answer = runtime.block_on(ask_daemon(PathBuf::from(socket), token, prompt, confirm));
    let Some(answer) = answer else {
        return ExitCode::FAILURE;
    };
    if answer.contains(['\r', '\n', '\0']) || (confirm && answer != "yes") {
        return ExitCode::FAILURE;
    }
    let mut stdout = std::io::stdout();
    if stdout
        .write_all(format!("{answer}\n").as_bytes())
        .and_then(|()| stdout.flush())
        .is_err()
    {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

async fn ask_daemon(
    socket: PathBuf,
    token: String,
    prompt: String,
    confirm: bool,
) -> Option<String> {
    let stream = tokio::time::timeout(
        HELPER_CONNECT_WITHIN,
        tokio::net::UnixStream::connect(socket),
    )
    .await
    .ok()?
    .ok()?;
    let client = Client::connect(
        Endpoint::Io(Box::new(stream)),
        ClientOptions {
            id: format!("cli-askpass-{}", uuid::Uuid::new_v4()),
            kind: ClientKind::Cli,
            name: "minicode-host --ssh-askpass".to_owned(),
            app: None,
            device: None,
            version: None,
            stamp: None,
            grant: None,
            features: Vec::new(),
            observer: None,
        },
    )
    .await
    .ok()?;
    let params = SshAskpassParams {
        token,
        prompt,
        confirm,
    };
    let answered = tokio::time::timeout(HELPER_ANSWER_WITHIN, client.call::<SshAskpass>(params))
        .await
        .ok()?
        .ok()?;
    Some(answered.answer)
}

#[cfg(test)]
mod token_tests {
    use std::fmt::Write as _;

    use minicode_kernel::Clock;
    use minicode_protocol::{AppId, ClientKind};
    use minicode_runtime::{ClientInfo, Clients, Via};

    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Scratch {
            let path =
                std::env::temp_dir().join(format!("mc-askpass-{}", uuid::Uuid::new_v4().simple()));
            std::fs::create_dir(&path).unwrap();
            Scratch(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    struct Capture(Arc<Mutex<String>>);

    struct Fields<'a>(&'a mut String);

    impl tracing::field::Visit for Fields<'_> {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            let _ = write!(self.0, "{}={value:?} ", field.name());
        }
    }

    impl tracing::Subscriber for Capture {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            span.record(&mut Fields(&mut self.0.lock().unwrap()));
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, values: &tracing::span::Record<'_>) {
            values.record(&mut Fields(&mut self.0.lock().unwrap()));
        }
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            event.record(&mut Fields(&mut self.0.lock().unwrap()));
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    struct Setup {
        _scratch: Scratch,
        askpass: Askpass,
        requests: ClientRequests,
        client: ClientId,
        connection: u64,
    }

    fn setup() -> Setup {
        let scratch = Scratch::new();
        let askpass = Askpass::new(
            &scratch.0,
            PathBuf::from("/nonexistent/minicode-host"),
            scratch.0.join("sock"),
        );
        let clients = Clients::new();
        let client = ClientId("d1".to_owned());
        let connection = clients
            .add(ClientInfo {
                id: client.clone(),
                kind: ClientKind::Desktop,
                name: "desktop".to_owned(),
                app: Some(AppId::MINICODE),
                features: Vec::new(),
                connected_at: 0,
                focused_at: None,
                window: None,
                via: Via::Socket,
                device: None,
            })
            .unwrap()
            .incarnation;
        Setup {
            _scratch: scratch,
            askpass,
            requests: ClientRequests::new(clients, Clock::system()),
            client,
            connection,
        }
    }

    impl Setup {
        fn route(&self) -> PromptRoute {
            PromptRoute {
                job_id: "job-1".to_owned(),
                client: self.client.clone(),
                connection: self.connection,
                machine_id: None,
            }
        }

        async fn ask(&self, token: &str) -> Result<SshAnswer, BackendError> {
            self.ask_with(token, "me@host's password:", false).await
        }

        async fn ask_with(
            &self,
            token: &str,
            prompt: &str,
            confirm: bool,
        ) -> Result<SshAnswer, BackendError> {
            let params = SshAskpassParams {
                token: token.to_owned(),
                prompt: prompt.to_owned(),
                confirm,
            };
            self.askpass
                .answer(&self.requests, params, &CancellationToken::new())
                .await
        }
    }

    fn token_of(run: &AskpassRun) -> String {
        run.environment()
            .into_iter()
            .find(|(name, _)| name == TOKEN_ENV)
            .and_then(|(_, value)| value.into_string().ok())
            .unwrap()
    }

    fn refused(result: Result<SshAnswer, BackendError>) -> BackendError {
        let error = result.unwrap_err();
        assert_eq!(
            (error.code, error.reason.as_deref()),
            (ErrorCode::Forbidden, Some("askpass_token")),
            "{}",
            error.message
        );
        error
    }

    #[test]
    fn only_the_whole_token_matches() {
        let secret = Secret::generate();
        assert_eq!(secret.0.len(), 43);
        assert!(secret.matches(&secret.0));
        let mut flipped = secret.0.clone().into_bytes();
        flipped[42] = if flipped[42] == b'A' { b'B' } else { b'A' };
        for wrong in [
            String::from_utf8(flipped).unwrap(),
            secret.0[..42].to_owned(),
            format!("{}A", secret.0),
            String::new(),
        ] {
            assert!(!secret.matches(&wrong), "{wrong:?}");
        }
        assert_ne!(Secret::generate().0, secret.0);
        assert_eq!(format!("{secret:?}"), "Secret(<redacted>)");
    }

    #[tokio::test]
    async fn a_wrong_or_revoked_token_is_refused_and_revoking_withdraws_the_prompt() {
        let logged = Arc::new(Mutex::new(String::new()));
        let _capture = tracing::subscriber::set_default(Capture(Arc::clone(&logged)));
        let setup = setup();
        let mut run = setup
            .askpass
            .register(Answers::Client(setup.route()))
            .unwrap();
        let token = token_of(&run);
        let mut pending = setup.requests.subscribe(&setup.client, setup.connection);

        let wrong = refused(setup.ask(&Secret::generate().0).await);
        assert!(!wrong.message.contains(&token));

        let asking = setup.ask(&token);
        tokio::pin!(asking);
        let shown = loop {
            tokio::select! {
                answered = &mut asking => panic!("the prompt ended unanswered: {answered:?}"),
                changed = pending.changed() => {
                    changed.unwrap();
                    let data = pending.borrow_and_update().data.to_value();
                    if !data["requests"].as_array().unwrap().is_empty() {
                        break data;
                    }
                }
            }
        };
        assert_eq!(shown["requests"][0]["kind"], "ssh.prompt");
        assert_eq!(shown["requests"][0]["params"]["kind"], "password");

        run.revoke();
        let withdrawn = asking.await.unwrap_err();
        assert_eq!(withdrawn.code, ErrorCode::Cancelled);
        assert_eq!(
            withdrawn.message,
            "the SSH connection ended before its prompt was answered"
        );
        pending.changed().await.unwrap();
        assert!(
            pending.borrow().data.to_value()["requests"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        refused(setup.ask(&token).await);

        run.remove_files();
        drop(run);
        let logged = logged.lock().unwrap();
        assert!(!logged.contains(&token), "the token was logged: {logged}");
    }

    #[tokio::test]
    async fn a_held_password_answers_one_password_prompt_and_asks_nobody() {
        use futures::FutureExt;

        let logged = Arc::new(Mutex::new(String::new()));
        let _capture = tracing::subscriber::set_default(Capture(Arc::clone(&logged)));
        let setup = setup();
        let run = setup
            .askpass
            .register(Answers::Client(setup.route()))
            .unwrap();
        let token = token_of(&run);
        let mut pending = setup.requests.subscribe(&setup.client, setup.connection);
        for (prompt, typed) in [
            ("Enter passphrase for key '/home/me/.ssh/id':", "phrase"),
            ("me@host's password:", "wrong-pw"),
            ("me@host's password:", "right-pw"),
        ] {
            let asking = setup.ask_with(&token, prompt, false);
            tokio::pin!(asking);
            let request_id = loop {
                tokio::select! {
                    answered = &mut asking => panic!("the prompt ended unanswered: {answered:?}"),
                    changed = pending.changed() => {
                        changed.unwrap();
                        let data = pending.borrow_and_update().data.to_value();
                        if let Some(id) = data["requests"][0]["requestId"].as_str() {
                            break id.to_owned();
                        }
                    }
                }
            };
            setup
                .requests
                .respond(
                    &setup.client,
                    setup.connection,
                    &request_id,
                    Ok(serde_json::json!({ "answer": typed })),
                )
                .unwrap();
            assert_eq!(asking.await.unwrap().answer, typed);
            if typed == "phrase" {
                assert!(run.accepted().is_none(), "a passphrase was kept");
            }
        }
        let accepted = run.accepted().expect("the accepted password wasn't kept");
        assert!(run.accepted().is_none());
        assert_eq!(format!("{accepted:?}"), "Password(<redacted>)");

        let held = setup.askpass.register(Answers::Held(accepted)).unwrap();
        let token = token_of(&held);
        pending.borrow_and_update();
        let ask = |prompt: &'static str, confirm: bool| {
            setup
                .ask_with(&token, prompt, confirm)
                .now_or_never()
                .expect("the held run waited, as if for a client")
        };
        let unanswered = |result: Result<SshAnswer, BackendError>| {
            let error = result.unwrap_err();
            assert_eq!(
                (error.code, error.reason.as_deref()),
                (ErrorCode::InteractionRequired, Some("prompt_unanswered"))
            );
        };
        unanswered(ask(
            "Are you sure you want to continue connecting (yes/no/[fingerprint])?",
            true,
        ));
        unanswered(ask("Enter passphrase for key '/home/me/.ssh/id':", false));
        assert_eq!(
            ask("me@host's password:", false).unwrap().answer,
            "right-pw"
        );
        unanswered(ask("me@host's password:", false));
        unanswered(ask("Verification code:", false));
        assert!(!pending.has_changed().unwrap(), "a client was asked");
        assert!(held.accepted().is_none());

        drop((run, held));
        let logged = logged.lock().unwrap();
        assert!(
            !logged.contains("right-pw"),
            "the password was logged: {logged}"
        );
    }

    #[tokio::test]
    async fn a_held_password_answers_only_the_prompt_it_was_typed_for() {
        use futures::FutureExt;

        let setup = setup();
        let run = setup
            .askpass
            .register(Answers::Client(setup.route()))
            .unwrap();
        let token = token_of(&run);
        let mut pending = setup.requests.subscribe(&setup.client, setup.connection);
        for (prompt, typed) in [
            ("me@jump's password:", "jump-pw"),
            ("me@target's password:", "target-pw"),
        ] {
            let asking = setup.ask_with(&token, prompt, false);
            tokio::pin!(asking);
            let request_id = loop {
                tokio::select! {
                    answered = &mut asking => panic!("the prompt ended unanswered: {answered:?}"),
                    changed = pending.changed() => {
                        changed.unwrap();
                        let data = pending.borrow_and_update().data.to_value();
                        if let Some(id) = data["requests"][0]["requestId"].as_str() {
                            break id.to_owned();
                        }
                    }
                }
            };
            let reply = Ok(serde_json::json!({ "answer": typed }));
            setup
                .requests
                .respond(&setup.client, setup.connection, &request_id, reply)
                .unwrap();
            assert_eq!(asking.await.unwrap().answer, typed);
        }
        let accepted = run.accepted().expect("the accepted password wasn't kept");

        let held = setup.askpass.register(Answers::Held(accepted)).unwrap();
        let token = token_of(&held);
        let ask = |prompt: &'static str| {
            setup
                .ask_with(&token, prompt, false)
                .now_or_never()
                .expect("the held run waited, as if for a client")
        };
        let error = ask("me@jump's password:").unwrap_err();
        assert_eq!(
            (error.code, error.reason.as_deref()),
            (ErrorCode::InteractionRequired, Some("prompt_unanswered"))
        );
        assert_eq!(ask("me@target's password:").unwrap().answer, "target-pw");
    }
}
