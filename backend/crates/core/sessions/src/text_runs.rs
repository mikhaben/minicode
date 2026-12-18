use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::command::{harness_not_run, validate_text_run};
use super::core::SessionLauncher;
use super::decide::{FLUSH_MS, batched};
use super::projects;
use minicode_harness::admission::{OccupantOwner, StopOccupant};
use minicode_harness::api::stream_text::join_stream_text;
use minicode_harness::api::{
    Harness, HarnessError, HarnessEvent, SIGNAL_CHANNEL_CAPACITY, TEXT_RUN_ENV, TextModelPick,
    TextRunRequest, TextRunSignal, TextRunSpec,
};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::lock;
use minicode_kernel::{CommandId, EnvMap, GuardConfig};
use minicode_protocol::sessions::{AgentModel, Block, RuntimeMode, Session, UserBlock};
use minicode_protocol::text_runs::{
    TextCancelReason, TextCancelResult, TextRun, TextRunParams, TextRunStarted, TextRunStatus,
    TextRunTimeout, TextRunView,
};
use minicode_protocol::{HarnessId, Method};
use minicode_runtime::receipts::signature;
use minicode_runtime::{TopicData, TopicItem, WorkFence, WorkKind, WorkLease};
use minicode_transcript::apply::{apply_harness_event, stop_streaming};
use minicode_transcript::models::{ModelOverlay, native_model_id, native_of};

mod retention;

use retention::Evicted;

const GIT_TEXT_TIMEOUT: Duration = Duration::from_secs(90);

pub(crate) const CANCELLED: &str = "Text run cancelled";

pub(crate) const WORK_TEXT_RUN: WorkKind = WorkKind::new("textRun");

#[derive(Debug, Clone)]
pub struct TextRunPlace {
    pub binary: PathBuf,
    pub env: EnvMap,
    pub guard: GuardConfig,
    pub state_dir: PathBuf,
}

#[derive(Debug, Clone)]
pub struct TextPrompt {
    pub cwd: PathBuf,
    pub prompt: String,
    pub timeout: Option<Duration>,
    pub session_model: Option<String>,
}

#[derive(Clone)]
pub struct TextRuns {
    inner: Arc<Inner>,
}

struct Inner {
    launcher: Arc<dyn SessionLauncher>,
    fence: WorkFence,
    models: Mutex<ModelOverlay>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    closing: bool,
    queues: HashMap<HarnessId, mpsc::UnboundedSender<Queued>>,
    jobs: HashMap<u64, Job>,
    next_job: u64,
    runs: HashMap<String, Run>,
    evicted: HashMap<String, Evicted>,
}

struct Job {
    label: String,
    run_id: Option<String>,
    cancel: CancellationToken,
    started: bool,
    done: watch::Sender<()>,
    _lease: WorkLease,
}

type Work = Box<dyn FnOnce(CancellationToken, OccupantOwner) -> BoxFuture<'static, ()> + Send>;

struct Queued {
    id: u64,
    work: Work,
}

struct Run {
    signature: String,
    job: u64,
    view: TextRunView,
    revision: u64,
    published: watch::Sender<TopicItem>,
    finished_at: Option<Instant>,
}

impl Run {
    fn publish(&mut self, edit: impl FnOnce(&mut TextRunView)) {
        edit(&mut self.view);
        self.revision += 1;
        self.published.send_replace(item(&self.view, self.revision));
        if self.finished() && self.finished_at.is_none() {
            self.finished_at = Some(Instant::now());
            self.view.text = String::new();
            self.view.blocks = Vec::new();
        }
    }

    fn bytes(&self) -> usize {
        match &self.published.borrow().data {
            TopicData::Json(text) => text.len(),
            TopicData::Value(value) => value.to_string().len(),
        }
    }

    fn finished(&self) -> bool {
        matches!(self.view.status, TextRunStatus::Done | TextRunStatus::Error)
    }
}

fn item(view: &TextRunView, revision: u64) -> TopicItem {
    TopicItem {
        data: TopicData::Json(serde_json::to_string(view).unwrap_or_else(|_| "null".to_owned())),
        cursor: revision.to_string(),
    }
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }
}

impl TextRuns {
    pub fn new(launcher: Arc<dyn SessionLauncher>, fence: WorkFence) -> TextRuns {
        let models = ModelOverlay::new(
            launcher
                .registered()
                .iter()
                .map(|harness| (harness.descriptor().id, harness.descriptor().models))
                .collect(),
        );
        TextRuns {
            inner: Arc::new(Inner {
                launcher,
                fence,
                models: Mutex::new(models),
                state: Mutex::new(State::default()),
            }),
        }
    }

    pub fn set_models(
        &self,
        harness: HarnessId,
        models: Vec<minicode_protocol::sessions::AgentModel>,
    ) {
        lock(&self.inner.models).set(harness, models);
    }

    pub fn set_default(&self, harness: HarnessId, id: String) {
        lock(&self.inner.models).set_default(harness, id);
    }

    pub async fn run(
        &self,
        run_id: CommandId,
        params: TextRunParams,
    ) -> Result<TextRunStarted, BackendError> {
        if self.inner.launcher.harness(params.harness).is_none() {
            return Err(harness_not_run().into());
        }
        validate_text_run(&params)?;
        let run_id = run_id.0;
        let signature = signature(TextRun::NAME, &params);
        if let Some(started) = self.replay(&run_id, &signature)? {
            return Ok(started);
        }
        let cwd = projects::real_dir(&params.cwd).await?;
        let (harness, spec) = self.runner(params.harness)?;
        let label = format!("{}:{run_id}", params.purpose);
        let request = RunRequest {
            harness,
            cwd: cwd.clone(),
            prompt: params.prompt.clone(),
            model: self.text_model(params.harness, params.model.as_deref(), None, &spec),
            settings: params.model_settings.clone(),
            thread: params.thread_id.clone(),
            ephemeral: params.ephemeral,
            timeout: match params.timeout {
                TextRunTimeout::Git => GIT_TEXT_TIMEOUT,
                TextRunTimeout::Default | TextRunTimeout::Unknown => spec.timeout,
            },
        };
        let lease = self.lease(&label).await?;
        let mut state = self.inner.state();
        if state.closing {
            return Err(stopping());
        }
        state.evict(Instant::now());
        if let Some(started) = replay_in(&state, &run_id, &signature)? {
            return Ok(started);
        }
        let view = TextRunView {
            run_id: run_id.clone(),
            purpose: params.purpose.clone(),
            status: TextRunStatus::Queued,
            text: String::new(),
            blocks: Vec::new(),
            error: None,
            provider_thread_id: None,
        };
        let (published, _) = watch::channel(item(&view, 0));
        let inner = Arc::clone(&self.inner);
        let id = run_id.clone();
        let work: Work =
            Box::new(move |cancel, owner| drive(inner, id, request, cancel, owner).boxed());
        let job = enqueue(
            &self.inner,
            &mut state,
            params.harness,
            label,
            Some(run_id.clone()),
            lease,
            work,
        );
        state.runs.insert(
            run_id.clone(),
            Run {
                signature,
                job,
                view,
                revision: 0,
                published,
                finished_at: None,
            },
        );
        Ok(TextRunStarted { run_id })
    }

    pub async fn cancel(&self, run_id: &str) -> Result<TextCancelResult, BackendError> {
        let wait = {
            let mut state = self.inner.state();
            state.evict(Instant::now());
            let evicted = state.evicted.contains_key(run_id);
            let run = match state.runs.get(run_id) {
                Some(run) => run,
                None if evicted => {
                    return Ok(TextCancelResult {
                        cancelled: false,
                        reason: Some(TextCancelReason::AlreadyFinished),
                    });
                }
                None => return Err(state.unknown_run(run_id)),
            };
            if run.finished() {
                return Ok(TextCancelResult {
                    cancelled: false,
                    reason: Some(TextCancelReason::AlreadyFinished),
                });
            }
            let job_id = run.job;
            match state.jobs.get(&job_id) {
                Some(job) if job.started => {
                    job.cancel.cancel();
                    Some(job.done.subscribe())
                }
                Some(_) => {
                    if let Some(job) = state.jobs.remove(&job_id) {
                        job.cancel.cancel();
                    }
                    if let Some(run) = state.runs.get_mut(run_id) {
                        run.publish(cancelled);
                    }
                    None
                }
                None => None,
            }
        };
        if let Some(mut done) = wait {
            let _ = done.changed().await;
        }
        Ok(TextCancelResult {
            cancelled: true,
            reason: None,
        })
    }

    pub(crate) async fn execute<T, F, Fut>(
        &self,
        harness: HarnessId,
        label: String,
        job: F,
    ) -> Result<T, BackendError>
    where
        F: FnOnce(CancellationToken, OccupantOwner) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, BackendError>> + Send + 'static,
        T: Send + 'static,
    {
        if self.inner.launcher.harness(harness).is_none() {
            return Err(unsupported(harness));
        }
        let lease = self.lease(&label).await?;
        let (reply, answer) = oneshot::channel();
        let work: Work = Box::new(move |cancel, owner| {
            async move {
                let _ = reply.send(job(cancel, owner).await);
            }
            .boxed()
        });
        {
            let mut state = self.inner.state();
            if state.closing {
                return Err(stopping());
            }
            enqueue(&self.inner, &mut state, harness, label, None, lease, work);
        }
        answer.await.unwrap_or_else(|_| Err(stopping()))
    }

    pub async fn prompt(
        &self,
        harness: HarnessId,
        label: String,
        prompt: TextPrompt,
    ) -> Result<String, BackendError> {
        let (runner, spec) = self.runner(harness)?;
        let request = RunRequest {
            harness: runner,
            cwd: prompt.cwd,
            prompt: prompt.prompt,
            model: self.text_model(harness, None, prompt.session_model.as_deref(), &spec),
            settings: Default::default(),
            thread: None,
            ephemeral: true,
            timeout: prompt.timeout.unwrap_or(spec.timeout),
        };
        let launcher = Arc::clone(&self.inner.launcher);
        self.execute(harness, label, move |cancel, owner| async move {
            let place = launcher.text_run_place(harness).await?;
            if cancel.is_cancelled() {
                return Err(run_failed(&HarnessError::Cancelled));
            }
            let request = request
                .with(launcher.as_ref(), place, cancel, owner)
                .await?;
            let runner = request
                .0
                .text_runner()
                .ok_or_else(|| unsupported(harness))?;
            let (signals, mut streamed) = mpsc::channel(SIGNAL_CHANNEL_CAPACITY);
            let drain = async move { while streamed.recv().await.is_some() {} };
            let (outcome, ()) = tokio::join!(runner.run(request.1, signals), drain);
            outcome.map_err(|error| run_failed(&error))
        })
        .await
    }

    pub async fn close(&self) {
        let waits: Vec<watch::Receiver<()>> = {
            let mut state = self.inner.state();
            state.closing = true;
            state.queues.clear();
            let queued: Vec<u64> = state
                .jobs
                .iter()
                .filter(|(_, job)| !job.started)
                .map(|(id, _)| *id)
                .collect();
            for id in queued {
                let Some(job) = state.jobs.remove(&id) else {
                    continue;
                };
                job.cancel.cancel();
                if let Some(run) = job.run_id.and_then(|run| state.runs.get_mut(&run)) {
                    run.publish(cancelled);
                }
            }
            state
                .jobs
                .values()
                .map(|job| {
                    job.cancel.cancel();
                    job.done.subscribe()
                })
                .collect()
        };
        for mut done in waits {
            let _ = done.changed().await;
        }
    }

    pub(crate) fn watch(&self, run_id: &str) -> Result<watch::Receiver<TopicItem>, BackendError> {
        let mut state = self.inner.state();
        state.evict(Instant::now());
        let run = state
            .runs
            .get(run_id)
            .ok_or_else(|| state.unknown_run(run_id))?;
        Ok(run.published.subscribe())
    }

    fn replay(
        &self,
        run_id: &str,
        signature: &str,
    ) -> Result<Option<TextRunStarted>, BackendError> {
        let mut state = self.inner.state();
        state.evict(Instant::now());
        replay_in(&state, run_id, signature)
    }

    fn runner(&self, harness: HarnessId) -> Result<(Arc<dyn Harness>, TextRunSpec), BackendError> {
        let integration = self
            .inner
            .launcher
            .harness(harness)
            .ok_or_else(|| unsupported(harness))?;
        let spec = integration
            .descriptor()
            .text_runs
            .clone()
            .filter(|_| integration.text_runner().is_some())
            .ok_or_else(|| unsupported(harness))?;
        Ok((integration, spec))
    }

    fn text_model(
        &self,
        harness: HarnessId,
        requested: Option<&str>,
        session_model: Option<&str>,
        spec: &TextRunSpec,
    ) -> Option<String> {
        let models = lock(&self.inner.models);
        match requested {
            Some(id) => Some(native_model_id(&models, id)).filter(|native| !native.is_empty()),
            None => {
                let provider = session_model
                    .and_then(|id| model_provider(&models, harness, id))
                    .or_else(|| models.harness_default(harness).and_then(provider_of));
                spec.model_pick
                    .and_then(|pick| {
                        catalog_text_model(&models, harness, pick, provider.as_deref())
                    })
                    .or_else(|| spec.default_model.clone())
            }
        }
    }

    async fn lease(&self, label: &str) -> Result<WorkLease, BackendError> {
        self.inner.fence.admit(WORK_TEXT_RUN, label).await
    }
}

fn replay_in(
    state: &State,
    run_id: &str,
    signature: &str,
) -> Result<Option<TextRunStarted>, BackendError> {
    let started = match state.runs.get(run_id) {
        Some(run) => &run.signature,
        None => match state.evicted.get(run_id) {
            Some(evicted) => &evicted.signature,
            None => return Ok(None),
        },
    };
    if started != signature {
        return Err(BackendError::new(
            ErrorCode::Conflict,
            format!("text run {run_id} was already started with another prompt"),
        )
        .with_reason("command_signature_mismatch"));
    }
    Ok(Some(TextRunStarted {
        run_id: run_id.to_owned(),
    }))
}

fn catalog_text_model(
    models: &ModelOverlay,
    harness: HarnessId,
    pick: TextModelPick,
    provider: Option<&str>,
) -> Option<String> {
    let hinted = |model: &AgentModel| {
        let label = format!(
            "{} {} {}",
            model.native_id.as_deref().unwrap_or_default(),
            model.name,
            model.id
        )
        .to_lowercase();
        pick.hints.iter().any(|hint| names_word(&label, hint))
    };
    let valid: Vec<&AgentModel> = models
        .models_for(harness)
        .into_iter()
        .filter(|model| {
            !pick.native_needs_slash
                || model
                    .native_id
                    .as_deref()
                    .is_some_and(|native| native.contains('/'))
        })
        .collect();
    let of_provider = valid.iter().find(|model| {
        provider.is_some() && provider_of(model).as_deref() == provider && hinted(model)
    });
    let chosen = of_provider
        .or_else(|| valid.iter().find(|model| hinted(model)))
        .or_else(|| valid.first().filter(|_| pick.native_needs_slash))?;
    if pick.native_needs_slash {
        return chosen
            .native_id
            .as_deref()
            .map(|native| native.trim().to_owned());
    }
    Some(native_of(chosen)).filter(|native| !native.is_empty())
}

fn names_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + word.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    })
}

fn provider_of(model: &AgentModel) -> Option<String> {
    model
        .provider
        .as_ref()
        .map(|provider| provider.id.clone())
        .filter(|id| !id.is_empty())
        .or_else(|| {
            let native = model.native_id.as_deref()?;
            native
                .split_once('/')
                .map(|(provider, _)| provider.to_owned())
        })
}

fn model_provider(models: &ModelOverlay, harness: HarnessId, id: &str) -> Option<String> {
    if let Some(model) = models
        .models_for(harness)
        .into_iter()
        .find(|model| model.id == id)
    {
        return provider_of(model);
    }
    native_model_id(models, id)
        .split_once('/')
        .map(|(provider, _)| provider.to_owned())
}

fn enqueue(
    inner: &Arc<Inner>,
    state: &mut State,
    harness: HarnessId,
    label: String,
    run_id: Option<String>,
    lease: WorkLease,
    work: Work,
) -> u64 {
    state.next_job += 1;
    let id = state.next_job;
    state.jobs.insert(
        id,
        Job {
            label,
            run_id,
            cancel: CancellationToken::new(),
            started: false,
            done: watch::Sender::new(()),
            _lease: lease,
        },
    );
    let queue = state.queues.entry(harness).or_insert_with(|| {
        let (queue, jobs) = mpsc::unbounded_channel();
        tokio::spawn(serve(Arc::downgrade(inner), jobs));
        queue
    });
    let _ = queue.send(Queued { id, work });
    id
}

async fn serve(inner: Weak<Inner>, mut jobs: mpsc::UnboundedReceiver<Queued>) {
    while let Some(Queued { id, work }) = jobs.recv().await {
        let Some(runs) = inner.upgrade() else {
            return;
        };
        let (cancel, owner) = {
            let mut state = runs.state();
            match state.jobs.get_mut(&id) {
                Some(job) if !job.cancel.is_cancelled() => {
                    job.started = true;
                    (job.cancel.clone(), job_owner(id, job))
                }
                _ => {
                    state.jobs.remove(&id);
                    continue;
                }
            }
        };
        work(cancel, owner).await;
        runs.state().jobs.remove(&id);
    }
}

fn job_owner(id: u64, job: &Job) -> OccupantOwner {
    let cancel = job.cancel.clone();
    let done = job.done.subscribe();
    let stop: StopOccupant = Arc::new(move || {
        let cancel = cancel.clone();
        let mut done = done.clone();
        async move {
            cancel.cancel();
            let _ = done.changed().await;
        }
        .boxed()
    });
    let kind = job.label.split(':').next().unwrap_or_default();
    OccupantOwner::TextRun {
        run_id: job
            .run_id
            .clone()
            .unwrap_or_else(|| format!("{}#{id}", job.label)),
        label: owner_label(kind).to_owned(),
        stop,
    }
}

fn owner_label(kind: &str) -> &str {
    match kind {
        "branch" => "branch name",
        "commit" => "commit message",
        "pr" => "pull request text",
        other => other,
    }
}

struct RunRequest {
    harness: Arc<dyn Harness>,
    cwd: PathBuf,
    prompt: String,
    model: Option<String>,
    settings: std::collections::BTreeMap<String, String>,
    thread: Option<String>,
    ephemeral: bool,
    timeout: Duration,
}

impl RunRequest {
    async fn with(
        self,
        launcher: &dyn SessionLauncher,
        place: TextRunPlace,
        cancel: CancellationToken,
        owner: OccupantOwner,
    ) -> Result<(Arc<dyn Harness>, TextRunRequest), BackendError> {
        let id = self.harness.descriptor().id;
        let (account, guard) = match launcher.gate() {
            Some(gate) => gate.bind(&place.guard, id, None, owner).await?,
            None => (None, place.guard),
        };
        let mut env = place.env;
        env.0.insert(TEXT_RUN_ENV.into(), "1".into());
        let request = TextRunRequest {
            cwd: self.cwd,
            binary: place.binary,
            env,
            prompt: self.prompt,
            model: self.model,
            settings: self.settings,
            thread: self.thread,
            ephemeral: self.ephemeral,
            timeout: self.timeout,
            cancel,
            guard,
            state_dir: place.state_dir,
            account,
        };
        Ok((self.harness, request))
    }
}

struct Publisher {
    inner: Arc<Inner>,
    run_id: String,
}

impl Publisher {
    fn publish(&self, edit: impl FnOnce(&mut TextRunView)) {
        let mut state = self.inner.state();
        if let Some(run) = state.runs.get_mut(&self.run_id) {
            run.publish(edit);
            if run.finished() {
                state.evict(Instant::now());
            }
        }
    }
}

async fn drive(
    inner: Arc<Inner>,
    run_id: String,
    request: RunRequest,
    cancel: CancellationToken,
    owner: OccupantOwner,
) {
    let publisher = Publisher {
        inner: Arc::clone(&inner),
        run_id,
    };
    publisher.publish(|view| view.status = TextRunStatus::Running);
    let harness_id = request.harness.descriptor().id;
    let mut fold = Fold::new(&publisher.run_id, harness_id, &request);
    let outcome = match inner.launcher.text_run_place(harness_id).await {
        Ok(_) if cancel.is_cancelled() => Err(run_failed(&HarnessError::Cancelled)),
        Ok(place) => {
            match request
                .with(inner.launcher.as_ref(), place, cancel.clone(), owner)
                .await
            {
                Ok((harness, request)) => match harness.text_runner() {
                    Some(runner) => stream(runner, request, &mut fold, &publisher).await,
                    None => Err(run_failed(&HarnessError::Unsupported {
                        operation: "text runs",
                    })),
                },
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(error),
    };
    fold.seal();
    let outcome = if cancel.is_cancelled() {
        Err(CANCELLED.to_owned())
    } else {
        outcome.map_err(|error| error.message)
    };
    publisher.publish(|view| {
        fold.show(view);
        match outcome {
            Ok(answer) => {
                view.status = TextRunStatus::Done;
                view.text = answer;
            }
            Err(error) => {
                view.status = TextRunStatus::Error;
                view.error = Some(error);
            }
        }
    });
}

async fn stream(
    runner: &dyn minicode_harness::api::TextRunner,
    request: TextRunRequest,
    fold: &mut Fold,
    publisher: &Publisher,
) -> Result<String, BackendError> {
    let (signals, mut streamed) = mpsc::channel(SIGNAL_CHANNEL_CAPACITY);
    let mut run = pin!(runner.run(request, signals));
    let mut flush_at: Option<Instant> = None;
    let mut open = true;
    let outcome = loop {
        tokio::select! {
            biased;
            outcome = &mut run => break outcome,
            signal = streamed.recv(), if open => match signal {
                Some(signal) => {
                    if fold.apply(signal) {
                        flush_at.get_or_insert_with(|| {
                            Instant::now() + Duration::from_millis(FLUSH_MS)
                        });
                    } else {
                        publisher.publish(|view| fold.show(view));
                        flush_at = None;
                    }
                }
                None => open = false,
            },
            () = sleep_until(flush_at) => {
                publisher.publish(|view| fold.show(view));
                flush_at = None;
            }
        }
    };
    while let Ok(signal) = streamed.try_recv() {
        fold.apply(signal);
    }
    outcome.map_err(|error| run_failed(&error))
}

async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

struct Fold {
    scratch: Session,
    text: String,
    thread: Option<String>,
}

impl Fold {
    fn new(run_id: &str, harness: HarnessId, request: &RunRequest) -> Fold {
        let prompt = Block::User(UserBlock {
            id: run_id.to_owned(),
            ..UserBlock::default()
        });
        Fold {
            scratch: Session {
                id: run_id.to_owned(),
                harness,
                model: request.model.clone().unwrap_or_default(),
                model_settings: request.settings.clone(),
                runtime_mode: RuntimeMode::Supervised,
                title: String::new(),
                cwd: request.cwd.to_string_lossy().into_owned(),
                busy: true,
                background_tasks: Vec::new(),
                background_agents: 0,
                native_agents: Vec::new(),
                provider_retry: None,
                pending_agent_messages: Vec::new(),
                queued_messages: Vec::new(),
                sending: Vec::new(),
                queue_status: None,
                queue_pause: None,
                uncertain_queue_ids: Vec::new(),
                editing_queued_message_id: None,
                usage_limit: None,
                provider_session_id: None,
                provider_transcript: None,
                handoff: None,
                context: None,
                linked_work_item: None,
                pending_question: None,
                branch: None,
                worktree_cwd: None,
                workspace_mode: None,
                worktree_base: None,
                worktree_removed: false,
                automation_id: None,
                parent_session_id: None,
                inbox_ask: None,
                blocks: vec![Arc::new(prompt)],
                fallback_disabled: false,
                fallback_models: Vec::new(),
            },
            text: String::new(),
            thread: None,
        }
    }

    fn apply(&mut self, signal: TextRunSignal) -> bool {
        match signal {
            TextRunSignal::Thread(thread) => {
                self.thread = Some(thread);
                false
            }
            TextRunSignal::Event(event) => {
                if let HarnessEvent::MessageDelta { text } = &event {
                    self.text = join_stream_text(&self.text, text);
                }
                apply_harness_event(&mut self.scratch, &event);
                batched(&event)
            }
        }
    }

    fn seal(&mut self) {
        stop_streaming(&mut self.scratch, 0);
    }

    fn show(&self, view: &mut TextRunView) {
        view.text.clone_from(&self.text);
        view.provider_thread_id.clone_from(&self.thread);
        view.blocks = self.scratch.blocks.iter().skip(1).cloned().collect();
    }
}

fn cancelled(view: &mut TextRunView) {
    view.status = TextRunStatus::Error;
    view.error = Some(CANCELLED.to_owned());
}

fn unsupported(harness: HarnessId) -> BackendError {
    BackendError::new(
        ErrorCode::Unsupported,
        format!("{} has no text runner on this machine", harness.as_str()),
    )
    .with_reason("text_runs_unsupported")
}

fn stopping() -> BackendError {
    BackendError::new(ErrorCode::Unavailable, "the text runner is stopping")
        .with_reason("stopping")
        .retryable()
}

fn run_failed(error: &HarnessError) -> BackendError {
    if let HarnessError::Refused(refused) = error {
        return refused.clone();
    }
    let code = match error {
        HarnessError::TimedOut { .. } => ErrorCode::Timeout,
        HarnessError::Cancelled => ErrorCode::Cancelled,
        HarnessError::Unsupported { .. } => ErrorCode::Unsupported,
        _ => ErrorCode::Unavailable,
    };
    let failed = BackendError::new(code, error.to_string());
    match error {
        HarnessError::VersionUnsupported { .. } => failed.with_reason("version_unsupported"),
        HarnessError::NotAuthenticated { .. } => failed.with_reason("not_authenticated"),
        _ => failed,
    }
}

#[cfg(test)]
mod tests;
