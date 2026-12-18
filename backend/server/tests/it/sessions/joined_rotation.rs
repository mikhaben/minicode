use super::scripts::{ended, text, tool};
use super::*;
use async_trait::async_trait;
use minicode_accounts::cli::AccountCli;
use minicode_accounts::credits::ResetCredits;
use minicode_accounts::env::{AccountsEnv, OpencodeEntry, OpencodeKeyStore, OpencodeKeys};
use minicode_accounts::gate::AccountGate;
use minicode_accounts::journal::Journal;
use minicode_accounts::leases::AccountLeases;
use minicode_accounts::manager::{AccountsLock, CredentialManager};
use minicode_accounts::notices::Notices;
use minicode_accounts::oauth::{RefreshDeps, Refresher};
use minicode_accounts::occupancy::Occupancy;
use minicode_accounts::operations::{AccountOperations, OperationsDeps, Pool};
use minicode_accounts::reconcile::Reconciler;
use minicode_accounts::restore::restore_parked;
use minicode_accounts::rotation::RotationService;
use minicode_accounts::signin::SignInService;
use minicode_accounts::store::AccountStore;
use minicode_accounts::usage::{ProviderTokenProbe, UsageService};
use minicode_accounts::{AccountEvents, AccountServices, AccountsModule};
use minicode_harness::admission::{
    RotationOutcome, RotationPreparation, RotationRequest, RotationSessions,
};
use minicode_harness::api::accounts::{
    BackupFile, Credential, LiveGuard, LoginSlot, SlotContext, SlotError, token_digest,
};
use minicode_harness::api::{
    CatalogContext, ControlOutcome, ExitReceipt, HarnessDescriptor, HarnessError, HarnessSession,
    InteractionReply, ModelCatalog, OpenedSession, ParkReceipt, SessionControl,
};
use minicode_harness::data_folders::DataFolders;
use minicode_host::internals::compose::SessionRotation;
use minicode_kernel::{ManualClock, SpawnRetention};
use minicode_platform::fs::{ensure_private_dir, write_atomic};
use minicode_platform::http::{HttpClient, HttpOutcome, HttpReadLimit, HttpRequest};
use minicode_protocol::accounts::{
    AccountProvider, AccountRotationSetParams, AccountsActivate, AccountsActivateParams,
    AccountsPark, AccountsParkParams, AccountsRotationSet, LimitWindow, LimitWindowKind,
    UsageReport,
};
use minicode_sessions::launcher::ProcessLauncher;
use std::sync::Mutex;
use tokio::sync::watch;

mod end_to_end;

struct WriteReceipts {
    entries: Mutex<Vec<String>>,
    changed: watch::Sender<()>,
}

struct ParkReleaseSessions {
    inner: SessionRotation,
    store: Store,
}

struct ReleaseRotationPauses(PathBuf);

impl Drop for ReleaseRotationPauses {
    fn drop(&mut self) {
        for point in [
            "accounts.op.before_finish",
            "accounts.rotation.after_snapshot",
            "accounts.rotation.before_release",
        ] {
            let _ = std::fs::write(self.0.join(format!("{point}.release")), b"");
        }
    }
}

impl RotationSessions for ParkReleaseSessions {
    fn changes(&self) -> watch::Receiver<()> {
        self.inner.changes()
    }
    fn pending(&self) -> BoxFuture<'_, Result<Vec<RotationRequest>, BackendError>> {
        self.inner.pending()
    }
    fn prepare(
        &self,
        request: RotationRequest,
    ) -> BoxFuture<'_, Result<RotationPreparation, BackendError>> {
        self.inner.prepare(request)
    }
    fn finish(
        &self,
        request: RotationRequest,
        outcome: RotationOutcome,
    ) -> BoxFuture<'_, Result<RotationPreparation, BackendError>> {
        async move {
            if outcome != RotationOutcome::Switched {
                let pending: i64 = self
                    .store
                    .read(|conn| {
                        Ok(conn.query_row(
                            "SELECT count(*) FROM account_operations WHERE provider = 'codex'",
                            [],
                            |row| row.get(0),
                        )?)
                    })
                    .await
                    .unwrap();
                assert_eq!(
                    pending, 0,
                    "rotation releases admission only after Park's mutation journal and fence drain"
                );
            }
            self.inner.finish(request, outcome).await
        }
        .boxed()
    }
    fn refusals(
        &self,
        provider: minicode_protocol::accounts::AccountProvider,
        place_id: String,
        credential: String,
    ) -> BoxFuture<'_, Result<Vec<String>, BackendError>> {
        self.inner.refusals(provider, place_id, credential)
    }
    fn explain(
        &self,
        provider: minicode_protocol::accounts::AccountProvider,
        reasons: Vec<(String, String)>,
    ) -> BoxFuture<'_, Result<(), BackendError>> {
        self.inner.explain(provider, reasons)
    }
    fn rotation_off(
        &self,
        provider: minicode_protocol::accounts::AccountProvider,
    ) -> BoxFuture<'_, Result<(), BackendError>> {
        self.inner.rotation_off(provider)
    }
}
type CredentialWrites = Arc<WriteReceipts>;
impl WriteReceipts {
    fn new() -> CredentialWrites {
        Arc::new(Self {
            entries: Mutex::new(Vec::new()),
            changed: watch::Sender::new(()),
        })
    }
    fn record(&self, label: String) {
        self.entries.lock().unwrap().push(label);
        self.changed.send_replace(());
    }
}

struct CredentialHarness {
    native: Arc<dyn Harness>,
    writes: CredentialWrites,
}
#[async_trait]
impl Harness for CredentialHarness {
    fn descriptor(&self) -> &HarnessDescriptor {
        self.native.descriptor()
    }
    fn rotation_place(&self, model: &str, provider: AccountProvider) -> Option<&'static str> {
        self.native.rotation_place(model, provider)
    }
    fn account_env(&self) -> Option<&dyn minicode_harness::api::AccountEnv> {
        self.native.account_env()
    }
    fn login_slot(&self, context: SlotContext) -> Option<Box<dyn LoginSlot>> {
        let label = format!("{}:{}", context.provider, context.place_id);
        let slot: Box<dyn LoginSlot> = if self.descriptor().id == minicode_integrations::claude::ID
        {
            Box::new(FileSlot {
                path: context.dir.join(".credentials.json"),
                guard: context.guard,
            })
        } else {
            self.native.login_slot(context)?
        };
        Some(Box::new(ObservedSlot {
            inner: slot,
            writes: self.writes.clone(),
            label,
        }))
    }
    async fn open(&self, _: OpenRequest) -> Result<OpenedSession, HarnessError> {
        Err(HarnessError::Unsupported {
            operation: "external fixture store",
        })
    }
}
struct ObservedSlot {
    inner: Box<dyn LoginSlot>,
    writes: CredentialWrites,
    label: String,
}
#[async_trait]
impl LoginSlot for ObservedSlot {
    async fn read(&self) -> Result<Option<Credential>, SlotError> {
        self.inner.read().await
    }
    async fn write(
        &self,
        credential: &Credential,
        expected: Option<Option<&Credential>>,
    ) -> Result<(), SlotError> {
        self.writes.record(format!("{}:write", self.label));
        self.inner.write(credential, expected).await
    }
    async fn clear(&self, expected: Option<&Credential>) -> Result<(), SlotError> {
        self.writes.record(format!("{}:clear", self.label));
        self.inner.clear(expected).await
    }
    async fn snapshot(&self) -> Result<Vec<(String, BackupFile)>, SlotError> {
        self.inner.snapshot().await
    }
    fn accepts(&self, credential: &Credential) -> bool {
        self.inner.accepts(credential)
    }
    async fn held_secrets(&self) -> Result<Option<[Option<String>; 2]>, SlotError> {
        self.inner.held_secrets().await
    }
    async fn require_rotation_provenance(&self) -> Result<(), SlotError> {
        self.inner.require_rotation_provenance().await
    }
    async fn unnamed_login(
        &self,
    ) -> Result<Option<minicode_harness::api::accounts::UnnamedLogin>, SlotError> {
        self.inner.unnamed_login().await
    }
    async fn held_login(
        &self,
        now: i64,
    ) -> Result<
        minicode_harness::api::accounts::HeldLogin,
        minicode_harness::api::accounts::NoHeldLogin,
    > {
        self.inner.held_login(now).await
    }
}
struct FileSlot {
    path: PathBuf,
    guard: LiveGuard,
}
#[async_trait]
impl LoginSlot for FileSlot {
    async fn read(&self) -> Result<Option<Credential>, SlotError> {
        self.guard.check(&self.path)?;
        match std::fs::read(&self.path) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes).unwrap())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => panic!("fixture credential read: {error}"),
        }
    }
    async fn write(
        &self,
        credential: &Credential,
        _: Option<Option<&Credential>>,
    ) -> Result<(), SlotError> {
        self.guard.check(&self.path)?;
        ensure_private_dir(self.path.parent().unwrap()).unwrap();
        write_atomic(&self.path, &serde_json::to_vec(credential).unwrap()).unwrap();
        Ok(())
    }
    async fn clear(&self, _: Option<&Credential>) -> Result<(), SlotError> {
        self.guard.check(&self.path)?;
        if self.path.exists() {
            std::fs::remove_file(&self.path).unwrap();
        }
        Ok(())
    }
    async fn snapshot(&self) -> Result<Vec<(String, BackupFile)>, SlotError> {
        Ok(self
            .read()
            .await?
            .map(|credential| {
                vec![(
                    ".credentials.json".into(),
                    BackupFile::Text(serde_json::to_string(&credential).unwrap()),
                )]
            })
            .unwrap_or_default())
    }
    async fn held_secrets(&self) -> Result<Option<[Option<String>; 2]>, SlotError> {
        Ok(self.read().await?.map(|credential| {
            let secrets = credential.secrets().unwrap();
            [secrets.access, secrets.refresh]
        }))
    }
    fn accepts(&self, credential: &Credential) -> bool {
        matches!(credential, Credential::ClaudeOauth { .. })
    }
}

struct NoNetwork;
#[async_trait]
impl HttpClient for NoNetwork {
    async fn send(&self, _request: HttpRequest) -> Result<HttpOutcome, HttpReadLimit> {
        Ok(HttpOutcome::Response {
            status: 200,
            headers: Vec::new(),
            body: bytes::Bytes::from_static(b"{}"),
        })
    }
}

#[derive(Clone)]
struct GoStore(PathBuf, CredentialWrites);
#[async_trait]
impl OpencodeKeys for GoStore {
    async fn open(&self) -> Result<Box<dyn OpencodeKeyStore>, BackendError> {
        Ok(Box::new(self.clone()))
    }
}
#[async_trait]
impl OpencodeKeyStore for GoStore {
    async fn list(&self) -> Result<Vec<OpencodeEntry>, BackendError> {
        let key = match std::fs::read_to_string(&self.0) {
            Ok(key) => key,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => panic!("fixture key read: {error}"),
        };
        Ok(if key.is_empty() {
            Vec::new()
        } else {
            vec![OpencodeEntry {
                id: "active".into(),
                label: "fixture".into(),
                active: true,
                key: Some(key),
            }]
        })
    }
    async fn create(
        &self,
        label: &str,
        key: &str,
        activate: bool,
    ) -> Result<OpencodeEntry, BackendError> {
        let active = activate || self.list().await?.is_empty();
        if !active {
            return Ok(OpencodeEntry {
                id: "inactive".into(),
                label: label.into(),
                active,
                key: Some(key.into()),
            });
        }
        self.1.record("opencode:create".into());
        write_atomic(&self.0, key.as_bytes()).unwrap();
        Ok(OpencodeEntry {
            id: "active".into(),
            label: label.into(),
            active,
            key: Some(key.into()),
        })
    }
    async fn activate(&self, _: &str) -> Result<(), BackendError> {
        panic!("fixture has only the currently active entry")
    }
    async fn remove(&self, _: &str) -> Result<(), BackendError> {
        self.1.record("opencode:remove".into());
        std::fs::remove_file(&self.0).unwrap();
        Ok(())
    }
    async fn close(self: Box<Self>) {}
}

type Admissions = Arc<Mutex<Vec<(HarnessId, SessionId, tokio::time::Instant)>>>;
struct ResumeStarts {
    arrived: watch::Sender<usize>,
}

struct ScriptedProcess {
    native: Arc<dyn Harness>,
    script: ScriptedHarness,
    admissions: Admissions,
    resumes: Arc<ResumeStarts>,
}
#[async_trait]
impl Harness for ScriptedProcess {
    fn descriptor(&self) -> &HarnessDescriptor {
        self.script.descriptor()
    }
    fn rotation_place(&self, model: &str, provider: AccountProvider) -> Option<&'static str> {
        self.native.rotation_place(model, provider)
    }
    async fn catalog(&self, _: CatalogContext) -> Result<ModelCatalog, HarnessError> {
        Ok(Vec::new())
    }
    async fn open(&self, mut request: OpenRequest) -> Result<OpenedSession, HarnessError> {
        if request.resume_required {
            self.resumes.arrived.send_modify(|count| *count += 1);
        }
        if let Some(env) = self.native.account_env() {
            env.apply(request.account.as_ref(), &mut request.env);
        }
        let held = request
            .guard
            .admission
            .as_ref()
            .map(|gate| gate.admit(&request.env, &request.cwd))
            .transpose()
            .map_err(HarnessError::Refused)?;
        let session_id = request.session_id.clone();
        let opened = self.script.open(request).await?;
        Ok(OpenedSession {
            session: Arc::new(LeasedSession {
                inner: opened.session,
                held: Mutex::new(held),
                admissions: self.admissions.clone(),
                harness: self.descriptor().id,
                session_id,
            }),
            signals: opened.signals,
            process: None,
            continuity: opened.continuity,
        })
    }
}
struct LeasedSession {
    inner: Arc<dyn HarnessSession>,
    held: Mutex<Option<Box<dyn SpawnRetention>>>,
    admissions: Admissions,
    harness: HarnessId,
    session_id: SessionId,
}
impl LeasedSession {
    fn exited(&self) {
        if let Some(held) = self.held.lock().unwrap().take() {
            held.exited();
        }
    }
}
#[async_trait]
impl HarnessSession for LeasedSession {
    async fn submit(&self, input: TurnInput) -> minicode_harness::api::Admission {
        let answer = self.inner.submit(input).await;
        if answer == minicode_harness::api::Admission::Accepted {
            self.admissions.lock().unwrap().push((
                self.harness,
                self.session_id.clone(),
                tokio::time::Instant::now(),
            ));
        }
        answer
    }
    async fn interrupt(&self) -> Result<(), HarnessError> {
        self.inner.interrupt().await
    }
    async fn respond(&self, id: RequestId, reply: InteractionReply) -> Result<(), HarnessError> {
        self.inner.respond(id, reply).await
    }
    async fn control(&self, op: SessionControl) -> Result<ControlOutcome, HarnessError> {
        self.inner.control(op).await
    }
    async fn park(&self) -> ParkReceipt {
        let receipt = self.inner.park().await;
        self.exited();
        receipt
    }
    async fn close(&self) -> ExitReceipt {
        let receipt = self.inner.close().await;
        self.exited();
        receipt
    }
}

#[derive(Clone, Copy)]
struct Case {
    harness: &'static str,
    provider: AccountProvider,
    place: &'static str,
    model: &'static str,
}
const CLAUDE: Case = Case {
    harness: "claude",
    provider: AccountProvider::Claude,
    place: "default",
    model: "claude:sonnet-5",
};
const CODEX: Case = Case {
    harness: "codex",
    provider: AccountProvider::Codex,
    place: "default",
    model: "codex:gpt-6-luna",
};
const PI_CODEX: Case = Case {
    harness: "pi",
    provider: AccountProvider::Codex,
    place: "@pi",
    model: "pi:openai-codex/gpt-6-luna",
};
const PI_CLAUDE: Case = Case {
    harness: "pi",
    provider: AccountProvider::Claude,
    place: "@pi",
    model: "pi:anthropic/claude-sonnet-5",
};
const GO: Case = Case {
    harness: "opencode",
    provider: AccountProvider::Opencode,
    place: "default",
    model: "opencode:opencode-go/kimi-k2.5",
};

fn credential(provider: AccountProvider, name: &str, now: i64) -> Credential {
    match provider {
        AccountProvider::Claude => Credential::ClaudeOauth {
            blob: json!({"claudeAiOauth":{"accessToken":format!("access-{name}"),"refreshToken":format!("refresh-{name}"),"expiresAt":now + 86_400_000,"scopes":["user:inference"]}}).to_string(),
            oauth_account: json!({"accountUuid":name,"organizationUuid":"org","emailAddress":format!("{name}@example.invalid"),"organizationType":"claude_max"}).to_string(),
        },
        AccountProvider::Codex => {
            use base64::Engine as _;
            let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json!({"exp":(now + 86_400_000)/1000,"https://api.openai.com/auth":{"chatgpt_account_id":name}}).to_string());
            let token = format!("e30.{claims}.fixture");
            Credential::CodexAuth { auth_json: json!({"auth_mode":"chatgpt","tokens":{"account_id":name,"access_token":token,"refresh_token":format!("refresh-{name}"),"id_token":format!("e30.{claims}.id")}}).to_string() }
        }
        AccountProvider::Opencode => Credential::Token { token: format!("go-{name}"), identity: None, expires_at: None },
        AccountProvider::Antigravity | AccountProvider::Unknown => {
            unreachable!("rotation fixtures cover pool providers only")
        }
    }
}
fn usage_identity(credential: &Credential) -> String {
    match credential {
        Credential::Token { token, .. } => format!("token:{}", token_digest(token)),
        _ => credential.identity_key().unwrap().unwrap(),
    }
}
async fn usage(store: &Store, key: String, identity: String, used: f64, now: i64) {
    let report = UsageReport {
        windows: vec![LimitWindow {
            observed_at: None,
            kind: LimitWindowKind::Weekly,
            model: None,
            label: "weekly".into(),
            used_percent: used,
            window_minutes: 10080,
            resets_at: Some(now + 3_600_000),
        }],
        resets: Vec::new(),
        failure: None,
        fetched_at: Some(now),
        retry_at: None,
        identity_key: Some(identity),
    };
    let raw = serde_json::to_string(&report).unwrap();
    store
        .write(move |tx| {
            tx.execute(
                "INSERT OR REPLACE INTO account_usage (source,result,fetched_at) VALUES (?1,?2,?3)",
                rusqlite::params![key, raw, now],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

struct Signals {
    store: Store,
    writes: watch::Receiver<()>,
    resumes: watch::Receiver<usize>,
    sessions: watch::Receiver<()>,
    accounts: watch::Receiver<()>,
    views: watch::Receiver<()>,
}
impl Signals {
    async fn until(&mut self, what: &str, ready: impl AsyncFn() -> bool) {
        let (send, mut expired) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(30));
            let _ = send.send(());
        });
        loop {
            if ready().await {
                return;
            }
            tokio::select! { _ = self.sessions.changed() => {}, _ = self.accounts.changed() => {}, _ = self.views.changed() => {}, _ = self.writes.changed() => {}, _ = self.resumes.changed() => {}, _ = &mut expired => {
                let rows = self.store.read(|conn| {
                    let mut stmt = conn.prepare("SELECT id,status,json_extract(body,'$.rotationContinuation.stage'),json_extract(body,'$.rotationContinuation.error') FROM sessions ORDER BY id")?;
                    Ok(stmt.query_map([], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,Option<String>>(2)?,r.get::<_,Option<String>>(3)?)))?.collect::<Result<Vec<_>,_>>()?)
                }).await.unwrap();
                panic!("{what}: no positive receipt within 30s wall-clock failure budget; stages={rows:?}")
            } }
        }
    }
}

fn script(
    foreground: &minicode_testkit::Gate,
    child: &minicode_testkit::Gate,
    completes: bool,
) -> Vec<ScriptStep> {
    let mut steps = vec![
        ScriptStep::Submit(minicode_harness::api::Admission::Accepted),
        tool("foreground"),
        ScriptStep::Emit(HarnessSignal::ExecutionState {
            running: vec!["native-child".into()],
            agents: Vec::new(),
            known: true,
        }),
        ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::BackgroundUpdated {
            tasks: Vec::new(),
            agents: 0,
        })),
        text("both running"),
        ScriptStep::Wait(foreground.clone()),
        ended("foreground"),
        text("foreground completed"),
        ScriptStep::Wait(child.clone()),
        ScriptStep::Emit(HarnessSignal::ExecutionState {
            running: Vec::new(),
            agents: Vec::new(),
            known: true,
        }),
        text("child completed"),
    ];
    if completes {
        steps.push(completed());
    } else {
        steps.push(ScriptStep::Interrupt);
        steps.push(ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }));
    }
    steps
}
