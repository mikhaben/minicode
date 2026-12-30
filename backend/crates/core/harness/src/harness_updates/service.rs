use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::FutureExt;
use tokio::io::{AsyncRead, AsyncReadExt};

use super::homebrew::keg_of;
use crate::admission::{OccupantOwner, run_workflow, stopped};
use crate::api::{UpdateSource, UpdateSpec};
use crate::binaries::HarnessBinaries;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::lock;
use minicode_kernel::{CommandId, EnvMap, GuardConfig};
use minicode_platform::process::{CommandSpec, ProcessError, spawn};
use minicode_protocol::providers::{ProviderBinary, ProviderParams, ProvidersUpdateRun};
use minicode_protocol::{HarnessId, Method};
use minicode_runtime::Admitted;
use minicode_runtime::receipts::{InFlight, signature};

pub const REGISTRY_TIMEOUT: Duration = Duration::from_secs(10);

pub const UPDATE_TIMEOUT: Duration = Duration::from_secs(300);

pub const COMMAND_STDERR_BYTES: usize = 8 * 1024 * 1024;

const READ_CHUNK: usize = 64 * 1024;

const UPDATE_FAILED: &str = "Update failed";

const NO_VERSION: &str = "CLI returned no valid version.";

#[async_trait]
pub trait RegistryClient: Send + Sync {
    async fn latest(&self, source: &UpdateSource) -> Result<String, BackendError>;
}

type Answer = Option<Result<String, BackendError>>;

#[derive(Default)]
pub struct ScriptedRegistry {
    answers: Mutex<HashMap<UpdateSource, VecDeque<Answer>>>,
    asked: Mutex<Vec<UpdateSource>>,
}

impl ScriptedRegistry {
    pub fn script(&self, source: UpdateSource, answer: Answer) {
        lock(&self.answers)
            .entry(source)
            .or_default()
            .push_back(answer);
    }

    pub fn asked(&self) -> Vec<UpdateSource> {
        lock(&self.asked).clone()
    }
}

#[async_trait]
impl RegistryClient for ScriptedRegistry {
    async fn latest(&self, source: &UpdateSource) -> Result<String, BackendError> {
        lock(&self.asked).push(source.clone());
        let answer = lock(&self.answers)
            .get_mut(source)
            .and_then(VecDeque::pop_front);
        match answer {
            Some(Some(answer)) => answer,
            Some(None) => futures::future::pending().await,
            None => Err(registry_unavailable(
                "update checks can't reach the update source in this build yet",
            )),
        }
    }
}

pub struct HarnessUpdates {
    binaries: HarnessBinaries,
    registered: BTreeSet<HarnessId>,
    updaters: BTreeMap<HarnessId, UpdateSpec>,
    registry: Arc<dyn RegistryClient>,
    claimed: AtomicBool,
    runs: InFlight<ProviderBinary>,
    running: Arc<Mutex<HashMap<HarnessId, CommandId>>>,
    changed: tokio::sync::watch::Sender<BTreeMap<HarnessId, u64>>,
}

impl HarnessUpdates {
    pub fn new(
        binaries: HarnessBinaries,
        registered: BTreeSet<HarnessId>,
        updaters: BTreeMap<HarnessId, UpdateSpec>,
        registry: Arc<dyn RegistryClient>,
    ) -> HarnessUpdates {
        HarnessUpdates {
            binaries,
            registered,
            updaters,
            registry,
            claimed: AtomicBool::new(false),
            runs: InFlight::new(),
            running: Arc::new(Mutex::new(HashMap::new())),
            changed: tokio::sync::watch::Sender::new(BTreeMap::new()),
        }
    }

    pub(super) fn changes(&self) -> tokio::sync::watch::Receiver<BTreeMap<HarnessId, u64>> {
        self.changed.subscribe()
    }

    pub fn check(&self) -> bool {
        !self.claimed.swap(true, Ordering::SeqCst)
    }

    pub fn desktops_attached(&self, attached: usize) {
        if attached == 0 {
            self.claimed.store(false, Ordering::SeqCst);
        }
    }

    pub async fn inspect(
        &self,
        provider: HarnessId,
        binary_path: Option<&str>,
    ) -> Result<ProviderBinary, BackendError> {
        let id = known(&self.registered, provider)?;
        let path = match binary_path.map(str::trim) {
            None => self.binaries.resolve(id).await,
            Some("") => self.binaries.resolve_at(id, None).await,
            Some(path) => self.binaries.resolve_at(id, Some(Path::new(path))).await,
        }
        .map_err(invalid_binary)?;
        Ok(self.describe(id, path).await)
    }

    pub async fn latest(&self, provider: HarnessId) -> Result<String, BackendError> {
        let spec = self.updater(provider)?;
        let binary = self.binaries.resolve(provider).await.ok();
        if let Some(binary) = &binary
            && let Some(keg) = keg_of(binary).await
        {
            return keg.latest(self.binaries.environment(binary).await).await;
        }
        let asked = self.registry.latest(&spec.source);
        let answer = tokio::time::timeout(REGISTRY_TIMEOUT, asked)
            .await
            .map_err(|_| {
                let label = match &spec.source {
                    UpdateSource::Npm { .. } => "the npm registry",
                    UpdateSource::ReleaseFeed { .. } => "the release feed",
                };
                registry_unavailable(&format!(
                    "{label} did not answer: registry_ms={}",
                    REGISTRY_TIMEOUT.as_millis()
                ))
            })??;
        let version = answer.trim();
        if version.is_empty() {
            let label = match &spec.source {
                UpdateSource::Npm { .. } => "npm registry",
                UpdateSource::ReleaseFeed { .. } => "release feed",
            };
            return Err(registry_unavailable(&format!(
                "{label} returned no version"
            )));
        }
        Ok(version.to_owned())
    }

    pub fn run(
        self: &Arc<Self>,
        command_id: &CommandId,
        params: &ProviderParams,
    ) -> Result<Admitted<ProviderBinary>, BackendError> {
        let spec = self.updater(params.provider)?.clone();
        let id = params.provider;
        let mut running = lock(&self.running);
        if let Some(other) = running.get(&id).filter(|other| *other != command_id) {
            return Err(BackendError::new(
                ErrorCode::Conflict,
                format!(
                    "{} is already being updated by command {}; wait for it to finish",
                    id.as_str(),
                    other.0
                ),
            )
            .with_reason("update_running"));
        }
        let updates = Arc::clone(self);
        let release = (Arc::clone(&self.running), command_id.clone());
        let mut started = false;
        let start = &mut started;
        let admitted = self.runs.admit(
            command_id,
            signature(ProvidersUpdateRun::NAME, params),
            move || {
                *start = true;
                async move {
                    let result = updates.update(id, &spec).await;
                    let (running, command_id) = release;
                    let mut running = lock(&running);
                    if running.get(&id) == Some(&command_id) {
                        running.remove(&id);
                    }
                    if result.is_ok() {
                        updates
                            .changed
                            .send_modify(|revisions| *revisions.entry(id).or_default() += 1);
                    }
                    result
                }
                .boxed()
            },
        )?;
        if started {
            running.insert(id, command_id.clone());
        }
        Ok(admitted)
    }

    async fn update(
        &self,
        id: HarnessId,
        spec: &UpdateSpec,
    ) -> Result<ProviderBinary, BackendError> {
        let binary = self.binaries.resolve(id).await.map_err(invalid_binary)?;
        let env = self.binaries.environment(&binary).await;
        let (program, args) = match keg_of(&binary).await {
            Some(keg) => (keg.brew.clone(), keg.upgrade_args()),
            None => (binary.clone(), spec.args.clone()),
        };
        let (program, args) = (program.as_path(), args.as_slice());
        let run = |guard: GuardConfig| async move {
            let updater = Updater {
                harness: id,
                program,
                args,
                env,
                guard: &guard,
            };
            updater.run(UPDATE_TIMEOUT).await
        };
        let owner = |stop| OccupantOwner::SelfUpdate {
            id: OccupantOwner::new_id(),
            stop,
        };
        run_workflow(self.binaries.gate(), self.binaries.guard(), id, owner, run)
            .await
            .unwrap_or_else(|| Err(stopped()))?;
        Ok(self.describe(id, binary).await)
    }

    async fn describe(&self, id: HarnessId, path: PathBuf) -> ProviderBinary {
        let (version, error) = match self.binaries.version(id, &path).await {
            Ok(version) if names_a_version(&version) => (Some(version), None),
            Ok(_) => (None, Some(NO_VERSION.to_owned())),
            Err(error) => (None, Some(error.to_string())),
        };
        ProviderBinary {
            path: path.display().to_string(),
            version,
            error,
            data_folder: self
                .binaries
                .data_folders()
                .and_then(|folders| folders.effective(id))
                .map(|folder| folder.path.display().to_string()),
        }
    }

    fn updater(&self, provider: HarnessId) -> Result<&UpdateSpec, BackendError> {
        let id = known(&self.registered, provider)?;
        self.updaters.get(&id).ok_or_else(|| {
            BackendError::new(
                ErrorCode::Unsupported,
                format!("{} has no updater here", id.as_str()),
            )
        })
    }
}

struct Updater<'a> {
    harness: HarnessId,
    program: &'a Path,
    args: &'a [String],
    env: EnvMap,
    guard: &'a GuardConfig,
}

impl Updater<'_> {
    async fn run(self, deadline: Duration) -> Result<(), BackendError> {
        let spec = CommandSpec {
            program: self.program.to_owned(),
            args: self.args.iter().map(Into::into).collect(),
            cwd: PathBuf::from("/"),
            env: self.env,
        };
        let mut child = spawn(spec, self.guard).map_err(|error| match error {
            ProcessError::Refused(refused) => refused,
            other => update_failed(other.to_string()),
        })?;
        drop(child.stdin.take());
        let (mut stdout, mut stderr) = (Tail::default(), Tail::default());
        let ran = async {
            tokio::join!(
                stdout.read(&mut child.stdout),
                stderr.read(&mut child.stderr)
            );
            child.wait().await
        };
        let ran = tokio::time::timeout(deadline, ran).await;
        match ran {
            Ok(exit) if exit.code == Some(0) => Ok(()),
            Ok(_) => Err(update_failed(update_failure(
                &stdout.text(),
                &stderr.text(),
            ))),
            Err(_) => {
                child.kill().await;
                let ms = deadline.as_millis();
                Err(BackendError::new(
                    ErrorCode::Timeout,
                    format!(
                        "{}'s updater did not finish and was stopped: update_ms={ms}, still \
                         running after {ms} ms",
                        self.harness.as_str()
                    ),
                )
                .with_reason("update_timed_out")
                .uncertain())
            }
        }
    }
}

#[derive(Default)]
struct Tail(VecDeque<u8>);

impl Tail {
    async fn read(&mut self, stream: &mut (impl AsyncRead + Unpin)) {
        let mut chunk = vec![0; READ_CHUNK];
        while let Ok(read) = stream.read(&mut chunk).await {
            if read == 0 {
                return;
            }
            self.push(&chunk[..read]);
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        self.0.extend(bytes);
        let excess = self.0.len().saturating_sub(COMMAND_STDERR_BYTES);
        self.0.drain(..excess);
    }

    fn text(&mut self) -> String {
        String::from_utf8_lossy(self.0.make_contiguous()).into_owned()
    }
}

fn update_failure(stdout: &str, stderr: &str) -> String {
    [stderr, stdout]
        .iter()
        .find_map(|text| text.lines().map(str::trim).rfind(|line| !line.is_empty()))
        .unwrap_or(UPDATE_FAILED)
        .to_owned()
}

fn names_a_version(text: &str) -> bool {
    text.split(|c: char| !c.is_ascii_digit() && c != '.')
        .any(|run| {
            run.split('.')
                .collect::<Vec<_>>()
                .windows(3)
                .any(|parts| parts.iter().all(|part| !part.is_empty()))
        })
}

fn known(registered: &BTreeSet<HarnessId>, provider: HarnessId) -> Result<HarnessId, BackendError> {
    if !registered.contains(&provider) {
        return Err(
            BackendError::new(ErrorCode::BadRequest, "provider names an unknown harness")
                .with_reason("unknown_harness"),
        );
    }
    Ok(provider)
}

fn invalid_binary(mut error: BackendError) -> BackendError {
    if error.code == ErrorCode::Unavailable
        && error.reason.as_deref() == Some("harness_binary_invalid")
    {
        error.code = ErrorCode::BadRequest;
    }
    error
}

fn update_failed(message: String) -> BackendError {
    BackendError::new(ErrorCode::Unavailable, message).with_reason("update_failed")
}

fn registry_unavailable(message: &str) -> BackendError {
    BackendError::new(ErrorCode::Unavailable, message)
        .with_reason("registry_unavailable")
        .retryable()
}

#[cfg(test)]
mod tests {
    use super::*;

    const VERSION_TEXTS: [&str; 6] = [
        "claude 2.1.3 (Claude Code)",
        "v1..2.3",
        "99999999999999999999.1.2 then 4.5.6",
        "only 1.2 here",
        "1.2.3.4",
        "build-7.8.9-beta",
    ];

    #[test]
    fn naming_a_version_needs_three_non_empty_dotted_runs_of_any_size() {
        let named: Vec<_> = VERSION_TEXTS
            .iter()
            .map(|text| names_a_version(text))
            .collect();
        assert_eq!(named, [true, false, true, false, true, true]);
    }
    use minicode_kernel::Clock;
    use minicode_platform::process::LoginEnvironment;
    use minicode_platform::store::Store;
    use minicode_runtime::settings::SCHEMA;
    use minicode_runtime::settings::SettingsService;

    const PI_PACKAGE: &str = "@earendil-works/pi-coding-agent";
    const AGY_FEED: &str = "https://antigravity.google/api/releases.json";

    fn pi_source() -> UpdateSource {
        UpdateSource::Npm {
            package: PI_PACKAGE.to_owned(),
        }
    }

    fn agy_source() -> UpdateSource {
        UpdateSource::ReleaseFeed {
            url: AGY_FEED.to_owned(),
            product: "cli".to_owned(),
        }
    }

    fn pi() -> HarnessId {
        HarnessId::new("pi")
    }

    fn agy() -> HarnessId {
        HarnessId::new("antigravity")
    }

    fn codex() -> HarnessId {
        HarnessId::new("codex")
    }

    fn unregistered() -> HarnessId {
        HarnessId::new("cursor")
    }

    fn updates(dir: &Path, registry: Arc<ScriptedRegistry>) -> Arc<HarnessUpdates> {
        let store = Store::open(
            &dir.join("host.db"),
            &[minicode_platform::store::ModuleSchema {
                id: "settings",
                schema: SCHEMA,
                migrations: &[],
            }],
        )
        .unwrap();
        let settings = SettingsService::new(store, Clock::system(), Default::default());
        let binaries = HarnessBinaries::new(
            settings,
            Arc::new(LoginEnvironment::new(None, true)),
            GuardConfig {
                guard_exe: PathBuf::from("/nonexistent/minicode-host"),
                admission: None,
            },
            None,
            [],
        );
        let updaters = BTreeMap::from([
            (
                pi(),
                UpdateSpec {
                    source: pi_source(),
                    args: vec!["update".to_owned(), "--self".to_owned()],
                },
            ),
            (
                agy(),
                UpdateSpec {
                    source: agy_source(),
                    args: vec!["update".to_owned()],
                },
            ),
        ]);
        let registered = BTreeSet::from([pi(), agy(), codex()]);
        Arc::new(HarnessUpdates::new(
            binaries, registered, updaters, registry,
        ))
    }

    fn reason(result: Result<impl std::fmt::Debug, BackendError>) -> (ErrorCode, Option<String>) {
        let error = result.expect_err("a failure");
        (error.code, error.reason)
    }

    #[tokio::test]
    async fn only_known_harnesses_with_an_updater_are_checked_or_updated() {
        let dir = tempfile::tempdir().unwrap();
        let registry = Arc::new(ScriptedRegistry::default());
        let updates = updates(dir.path(), Arc::clone(&registry));
        let unknown = ProviderParams {
            provider: unregistered(),
        };
        let bad = (ErrorCode::BadRequest, Some("unknown_harness".to_owned()));
        assert_eq!(reason(updates.latest(unregistered()).await), bad);
        assert_eq!(reason(updates.inspect(unregistered(), None).await), bad);
        assert_eq!(
            reason(updates.run(&CommandId("c1".into()), &unknown).map(|_| ())),
            bad
        );
        let codex_params = ProviderParams { provider: codex() };
        assert_eq!(
            reason(
                updates
                    .run(&CommandId("c2".into()), &codex_params)
                    .map(|_| ())
            ),
            (ErrorCode::Unsupported, None)
        );
        assert_eq!(
            reason(updates.latest(codex()).await),
            (ErrorCode::Unsupported, None)
        );
        assert!(registry.asked().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn the_latest_version_comes_from_the_descriptors_source() {
        let dir = tempfile::tempdir().unwrap();
        let registry = Arc::new(ScriptedRegistry::default());
        let updates = updates(dir.path(), Arc::clone(&registry));
        registry.script(pi_source(), Some(Ok(" 1.18.33 ".to_owned())));
        registry.script(pi_source(), Some(Ok(" ".to_owned())));
        registry.script(pi_source(), None);
        registry.script(agy_source(), Some(Ok(" 1.6.4 ".to_owned())));
        registry.script(agy_source(), None);
        assert_eq!(updates.latest(pi()).await.unwrap(), "1.18.33");
        let unavailable = (
            ErrorCode::Unavailable,
            Some("registry_unavailable".to_owned()),
        );
        assert_eq!(reason(updates.latest(pi()).await), unavailable);
        let silent = updates.latest(pi()).await.unwrap_err();
        assert_eq!(
            (silent.code, silent.reason.as_deref()),
            (ErrorCode::Unavailable, Some("registry_unavailable"))
        );
        assert!(silent.message.ends_with("registry_ms=10000"), "{silent:?}");
        assert_eq!(reason(updates.latest(pi()).await), unavailable);
        assert_eq!(updates.latest(agy()).await.unwrap(), "1.6.4");
        let agy_silent = updates.latest(agy()).await.unwrap_err();
        assert_eq!(
            (agy_silent.code, agy_silent.reason.as_deref()),
            (ErrorCode::Unavailable, Some("registry_unavailable"))
        );
        assert!(
            agy_silent.message.ends_with("registry_ms=10000"),
            "{agy_silent:?}"
        );
        assert_eq!(
            registry.asked(),
            [
                pi_source(),
                pi_source(),
                pi_source(),
                pi_source(),
                agy_source(),
                agy_source()
            ]
        );
    }

    #[tokio::test]
    async fn the_launch_check_is_claimed_once_until_the_last_desktop_detaches() {
        let dir = tempfile::tempdir().unwrap();
        let updates = updates(dir.path(), Arc::new(ScriptedRegistry::default()));
        assert!(updates.check());
        assert!(!updates.check());
        updates.desktops_attached(2);
        updates.desktops_attached(1);
        assert!(!updates.check());
        updates.desktops_attached(0);
        updates.desktops_attached(1);
        assert!(updates.check());
        assert!(!updates.check());
    }

    #[test]
    fn a_failed_update_reports_the_last_line_it_printed() {
        assert_eq!(
            update_failure(
                "checking\n",
                "npm ERR! code EACCES\nnpm ERR! permission denied\n\n"
            ),
            "npm ERR! permission denied"
        );
        assert_eq!(update_failure("no write access\n", ""), "no write access");
        assert_eq!(update_failure("", " \n"), "Update failed");
        let mut tail = Tail::default();
        tail.push(&vec![b'a'; COMMAND_STDERR_BYTES]);
        tail.push(b"\nlast line\n");
        assert_eq!(tail.0.len(), COMMAND_STDERR_BYTES);
        assert_eq!(update_failure("", &tail.text()), "last line");
    }

    #[test]
    fn a_version_is_three_dotted_numbers_anywhere() {
        for good in [
            "2.1.4 (Claude Code)",
            "codex-cli 0.160.0",
            "v1.2.3",
            "pi1.2.3.4",
        ] {
            assert!(names_a_version(good), "{good}");
        }
        for bad in ["", "1.2", "1..2.3", "dev build", "1.2.x"] {
            assert!(!names_a_version(bad), "{bad}");
        }
    }
}
