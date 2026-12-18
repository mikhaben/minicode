use super::retention::{FINISHED_RETENTION, FINISHED_RUN_BYTES, FINISHED_RUNS};
use super::*;
use crate::core::configure::AppliedConfig;
use crate::core::fixtures::{descriptor, every_capability};
use minicode_harness::api::{OpenRequest, ResumeRef, TextModelPick};
use minicode_integrations::{claude, codex, opencode, pi};
use minicode_platform::store::Store;
use minicode_protocol::sessions::{AgentModel, ModelProvider};
use minicode_runtime::ReserveOutcome;
use minicode_runtime::backend::SCHEMA;
use minicode_testkit::{Call, Gate, ScriptedHarness, TextStep};

const SPEC_TIMEOUT: Duration = Duration::from_secs(45);

struct Launcher {
    harness: ScriptedHarness,
    runnerless: ScriptedHarness,
}

impl SessionLauncher for Launcher {
    fn harness(&self, id: HarnessId) -> Option<Arc<dyn Harness>> {
        self.registered()
            .into_iter()
            .find(|harness| harness.descriptor().id == id)
    }

    fn registered(&self) -> Vec<Arc<dyn Harness>> {
        vec![
            Arc::new(self.harness.clone()),
            Arc::new(self.runnerless.clone()),
        ]
    }

    fn open_request(
        &self,
        _session: &Session,
        _resume: Option<ResumeRef>,
        _owner: OccupantOwner,
    ) -> BoxFuture<'_, Result<OpenRequest, BackendError>> {
        no_session()
    }

    fn applied_config(
        &self,
        _session: &Session,
    ) -> BoxFuture<'_, Result<AppliedConfig, BackendError>> {
        no_session()
    }

    fn text_run_place(&self, _id: HarnessId) -> BoxFuture<'_, Result<TextRunPlace, BackendError>> {
        let place = TextRunPlace {
            binary: PathBuf::from("scripted"),
            env: EnvMap::default(),
            guard: GuardConfig {
                guard_exe: PathBuf::from("/nonexistent/guard"),
                admission: None,
            },
            state_dir: PathBuf::from("/nonexistent/state"),
        };
        async move { Ok(place) }.boxed()
    }
}

fn no_session<T: Send + 'static>() -> BoxFuture<'static, Result<T, BackendError>> {
    async {
        Err(BackendError::new(
            ErrorCode::Internal,
            "text runs open no session",
        ))
    }
    .boxed()
}

fn spec() -> TextRunSpec {
    TextRunSpec {
        timeout: SPEC_TIMEOUT,
        threads: true,
        default_model: Some("text-model".to_owned()),
        borrowable: true,
        model_pick: None,
    }
}

fn product() -> ModelOverlay {
    ModelOverlay::new(
        [
            claude::harness(),
            codex::harness(),
            opencode::harness(),
            pi::harness(),
        ]
        .iter()
        .map(|harness| (harness.descriptor().id, harness.descriptor().models))
        .collect(),
    )
}

fn pick(harness: Box<dyn Harness>) -> TextModelPick {
    harness
        .descriptor()
        .text_runs
        .as_ref()
        .and_then(|spec| spec.model_pick)
        .expect("a catalog pick")
}

fn scripted(script: Vec<TextStep>) -> ScriptedHarness {
    ScriptedHarness::new(Vec::new()).with_text_runs(spec(), script)
}

fn answer(text: &str) -> Vec<TextStep> {
    vec![
        TextStep::Emit(delta(text)),
        TextStep::Return(Ok(text.to_owned())),
    ]
}

fn delta(text: &str) -> TextRunSignal {
    TextRunSignal::Event(HarnessEvent::MessageDelta { text: text.into() })
}

struct Lab {
    dir: tempfile::TempDir,
    runs: TextRuns,
    fence: WorkFence,
}

impl Lab {
    async fn new(harness: &ScriptedHarness) -> Lab {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(
            &dir.path().join("host.db"),
            &[minicode_platform::store::ModuleSchema {
                id: "backend",
                schema: SCHEMA,
                migrations: &[],
            }],
        )
        .unwrap();
        let fence = WorkFence::open(store).await.unwrap();
        let runs = TextRuns::new(
            Arc::new(Launcher {
                harness: harness.clone(),
                runnerless: ScriptedHarness::new(Vec::new())
                    .with_descriptor(descriptor(pi::ID, every_capability())),
            }),
            fence.clone(),
        );
        Lab { dir, runs, fence }
    }

    fn params(&self, kind: &str) -> TextRunParams {
        TextRunParams {
            harness: claude::ID,
            model: None,
            model_settings: Default::default(),
            cwd: self.dir.path().to_string_lossy().into_owned(),
            prompt: format!("Prompt {kind}"),
            purpose: kind.to_owned(),
            ephemeral: matches!(kind, "title" | "branch" | "commit" | "pr"),
            timeout: if matches!(kind, "commit" | "pr") {
                TextRunTimeout::Git
            } else {
                TextRunTimeout::Default
            },
            thread_id: None,
        }
    }

    async fn start(&self, id: &str, params: TextRunParams) -> Result<TextRunStarted, BackendError> {
        self.runs.run(CommandId(id.to_owned()), params).await
    }

    async fn until(&self, id: &str, done: impl Fn(&TextRunView) -> bool) -> TextRunView {
        let mut published = self.runs.watch(id).unwrap();
        loop {
            let view = view_of(&published.borrow_and_update());
            if done(&view) {
                return view;
            }
            published.changed().await.unwrap();
        }
    }

    fn view(&self, id: &str) -> TextRunView {
        view_of(&self.runs.watch(id).unwrap().borrow())
    }

    async fn text_runs_running(&self) -> u32 {
        self.fence.running().await.unwrap().get(WORK_TEXT_RUN)
    }
}

fn view_of(item: &TopicItem) -> TextRunView {
    serde_json::from_value(item.data.to_value()).unwrap()
}

fn finished(view: &TextRunView) -> bool {
    matches!(view.status, TextRunStatus::Done | TextRunStatus::Error)
}

#[tokio::test(start_paused = true)]
async fn quiet_lookups_expire_views_but_keep_command_replays() {
    for lookup in ["watch", "cancel", "replay"] {
        let harness = scripted(answer("Done"));
        let lab = Lab::new(&harness).await;
        let params = lab.params("title");
        lab.start("old", params.clone()).await.unwrap();
        lab.until("old", finished).await;
        tokio::time::advance(FINISHED_RETENTION + Duration::from_secs(1)).await;
        match lookup {
            "watch" => assert_eq!(
                lab.runs.watch("old").unwrap_err().reason.as_deref(),
                Some("text_run_not_found")
            ),
            "cancel" => {
                let result = lab.runs.cancel("old").await.unwrap();
                assert!(!result.cancelled);
                assert_eq!(result.reason, Some(TextCancelReason::AlreadyFinished));
            }
            _ => {
                lab.start("old", params.clone()).await.unwrap();
            }
        }
        assert!(!lab.runs.inner.state().runs.contains_key("old"), "{lookup}");
        assert_eq!(lab.start("old", params).await.unwrap().run_id, "old");
        assert_eq!(requests(&harness).len(), 1);
        lab.runs.close().await;
    }
}

#[tokio::test(start_paused = true)]
async fn finished_runs_over_the_byte_budget_leave_oldest_first() {
    let long = "x".repeat(FINISHED_RUN_BYTES / 8);
    let harness = scripted(answer(&long));
    let lab = Lab::new(&harness).await;
    for index in 0..6 {
        let id = format!("run-{index}");
        lab.start(&id, lab.params("title")).await.unwrap();
        assert_eq!(lab.until(&id, finished).await.text, long);
    }
    for gone in ["run-0", "run-1", "run-2"] {
        let error = lab.runs.watch(gone).unwrap_err();
        assert_eq!(error.code, ErrorCode::NotFound);
        assert_eq!(error.reason.as_deref(), Some("text_run_not_found"));
        let limit = error.limit.unwrap();
        assert_eq!(limit.max, FINISHED_RUN_BYTES as u64);
        assert!(limit.actual > limit.max);
        assert!(error.message.ends_with(&limit.to_string()));
        lab.start(gone, lab.params("title")).await.unwrap();
        assert_eq!(
            lab.runs.cancel(gone).await.unwrap().reason,
            Some(TextCancelReason::AlreadyFinished)
        );
    }
    for kept in ["run-3", "run-4", "run-5"] {
        assert_eq!(lab.view(kept).text, long);
    }
    assert_eq!(
        requests(&harness).len(),
        6,
        "a released run never runs again"
    );
    lab.runs.close().await;
}

#[tokio::test(start_paused = true)]
async fn the_newest_finished_run_stays_readable_at_any_size() {
    let long = "x".repeat(FINISHED_RUN_BYTES / 2);
    let harness = scripted(answer(&long));
    let lab = Lab::new(&harness).await;
    lab.start("huge", lab.params("title")).await.unwrap();
    assert_eq!(lab.until("huge", finished).await.text.len(), long.len());
    assert_eq!(lab.view("huge").text.len(), long.len());
    assert!(lab.runs.inner.state().runs["huge"].bytes() > FINISHED_RUN_BYTES);
    lab.runs.close().await;
}

#[tokio::test(start_paused = true)]
async fn every_run_the_count_allows_stays_at_its_usual_size() {
    let reply = "x".repeat(8_000);
    let harness = scripted(answer(&reply));
    let lab = Lab::new(&harness).await;
    for index in 0..FINISHED_RUNS {
        let id = format!("run-{index}");
        lab.start(&id, lab.params("title")).await.unwrap();
        lab.until(&id, finished).await;
    }
    for index in 0..FINISHED_RUNS {
        let view = lab.view(&format!("run-{index}"));
        assert_eq!(view.status, TextRunStatus::Done);
        assert_eq!(view.text, reply);
        assert_eq!(view.blocks.len(), 1);
    }
    lab.runs.close().await;
}

fn running(view: &TextRunView) -> bool {
    view.status == TextRunStatus::Running
}

fn requests(harness: &ScriptedHarness) -> Vec<TextRunRequest> {
    harness
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            Call::TextRun(request) => Some(request),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn every_kind_runs_once_and_converges_on_its_answer() {
    for kind in [
        "title", "branch", "commit", "pr", "review", "brief", "question",
    ] {
        let gate = Gate::default();
        let harness = scripted(vec![
            TextStep::Wait(gate.clone()),
            TextStep::Emit(delta("Hello")),
            TextStep::Emit(delta(" world")),
            TextStep::Return(Ok("Hello world".to_owned())),
        ]);
        let lab = Lab::new(&harness).await;
        let id = kind;
        let params = lab.params(kind);
        assert_eq!(lab.start(id, params.clone()).await.unwrap().run_id, id);
        lab.until(id, running).await;
        assert_eq!(lab.text_runs_running().await, 1, "{kind:?}");
        gate.release();
        let done = lab.until(id, finished).await;
        assert_eq!(
            (done.status, done.text.as_str(), done.error.as_deref()),
            (TextRunStatus::Done, "Hello world", None),
            "{kind:?}"
        );
        let [reply] = &done.blocks[..] else {
            panic!("{kind:?}: {:?}", done.blocks);
        };
        let Block::Assistant(reply) = &**reply else {
            panic!("{kind:?}: {reply:?}");
        };
        assert_eq!(
            (reply.text.as_str(), reply.streaming),
            ("Hello world", false)
        );
        assert_eq!(lab.text_runs_running().await, 0, "{kind:?}");
        assert_eq!(lab.start(id, params.clone()).await.unwrap().run_id, id);
        assert_eq!(
            requests(&harness).len(),
            1,
            "{kind:?}: replayed as a new run"
        );
        let retry = TextRunParams {
            prompt: "Conflicting retry".to_owned(),
            ..params
        };
        let conflict = lab.start(id, retry).await.unwrap_err();
        assert_eq!(
            (conflict.code, conflict.reason.as_deref()),
            (ErrorCode::Conflict, Some("command_signature_mismatch"))
        );
    }
}

#[tokio::test]
async fn every_run_is_marked_as_a_text_run_in_the_native_place() {
    use std::ffi::OsStr;

    let harness = scripted(vec![TextStep::Return(Ok("Done".to_owned()))]);
    let lab = Lab::new(&harness).await;
    lab.start("marked", lab.params("title")).await.unwrap();
    lab.until("marked", finished).await;
    let [request] = &requests(&harness)[..] else {
        panic!("{:?}", harness.calls());
    };
    assert_eq!(
        request
            .env
            .0
            .get(OsStr::new(TEXT_RUN_ENV))
            .map(|v| v.as_os_str()),
        Some(OsStr::new("1"))
    );
    assert_eq!(request.account, None);
}

#[test]
fn a_runner_failure_names_its_reason() {
    let reason = |error: HarnessError| {
        let failed = run_failed(&error);
        (failed.code, failed.reason)
    };
    let old = HarnessError::VersionUnsupported {
        found: "1.0.0".into(),
        supported: "2.x".into(),
    };
    assert_eq!(
        reason(old),
        (ErrorCode::Unavailable, Some("version_unsupported".into()))
    );
    let signed_out = HarnessError::NotAuthenticated {
        hint: "Run `codex login`".into(),
    };
    assert_eq!(
        reason(signed_out),
        (ErrorCode::Unavailable, Some("not_authenticated".into()))
    );
    let failed = HarnessError::Failed {
        message: "boom".into(),
    };
    assert_eq!(reason(failed), (ErrorCode::Unavailable, None));
}

#[tokio::test]
async fn a_cancel_waits_for_the_running_runner() {
    let harness = scripted(vec![TextStep::Wait(Gate::default())]);
    let lab = Lab::new(&harness).await;
    lab.start("cancel", lab.params("question")).await.unwrap();
    lab.until("cancel", running).await;
    let cancelled = lab.runs.cancel("cancel").await.unwrap();
    assert_eq!(
        cancelled,
        TextCancelResult {
            cancelled: true,
            reason: None
        }
    );
    let view = lab.view("cancel");
    assert_eq!(
        (view.status, view.error.as_deref()),
        (TextRunStatus::Error, Some(CANCELLED))
    );
    assert_eq!(lab.text_runs_running().await, 0);
    assert_eq!(
        lab.runs.cancel("cancel").await.unwrap(),
        TextCancelResult {
            cancelled: false,
            reason: Some(TextCancelReason::AlreadyFinished)
        }
    );
    let unknown = lab.runs.cancel("nobody").await.unwrap_err();
    assert_eq!(unknown.code, ErrorCode::NotFound);
}

#[tokio::test]
async fn a_queued_cancel_touches_nothing_else_and_an_update_refuses_new_runs() {
    let gate = Gate::default();
    let harness = scripted(answer("Done")).then_text(vec![
        TextStep::Wait(gate.clone()),
        TextStep::Return(Ok("Done".into())),
    ]);
    let lab = Lab::new(&harness).await;
    lab.start("active", lab.params("question")).await.unwrap();
    lab.until("active", running).await;
    lab.start("queued", lab.params("title")).await.unwrap();
    assert_eq!(lab.text_runs_running().await, 2);
    lab.runs.cancel("queued").await.unwrap();
    assert_eq!(lab.view("queued").error.as_deref(), Some(CANCELLED));
    assert_eq!(lab.text_runs_running().await, 1);
    gate.release();
    let active = lab.until("active", finished).await;
    assert_eq!(active.status, TextRunStatus::Done);
    assert_eq!(requests(&harness).len(), 1);
    assert_eq!(lab.text_runs_running().await, 0);
    assert_eq!(
        lab.fence.reserve(&"a".repeat(64)).await.unwrap(),
        ReserveOutcome::Reserved
    );
    let refused = lab
        .start("reserved", lab.params("question"))
        .await
        .unwrap_err();
    assert_eq!(
        (refused.code, refused.reason.as_deref()),
        (ErrorCode::Busy, Some("update_reserved"))
    );
    assert_eq!(requests(&harness).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn daemon_jobs_and_runs_share_the_harness_queue() {
    let harness =
        scripted(answer("Finished")).then_text(vec![TextStep::Return(Err(HarnessError::Failed {
            message: "Provider refused".into(),
        }))]);
    let lab = Lab::new(&harness).await;
    let gate = Gate::default();
    let (began, mut beginning) = mpsc::channel(1);
    let job = {
        let (runs, gate) = (lab.runs.clone(), gate.clone());
        tokio::spawn(async move {
            let label = "title:s1".to_owned();
            runs.execute(claude::ID, label, move |_cancel, _owner| async move {
                let _ = began.send(()).await;
                gate.released().await;
                Ok::<_, BackendError>("named")
            })
            .await
        })
    };
    beginning.recv().await.unwrap();
    lab.start("after-name", lab.params("question"))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(lab.text_runs_running().await, 2);
    assert!(requests(&harness).is_empty());
    assert_eq!(lab.view("after-name").status, TextRunStatus::Queued);
    gate.release();
    assert_eq!(job.await.unwrap().unwrap(), "named");
    let failed = lab.until("after-name", finished).await;
    assert_eq!(
        (failed.status, failed.error.as_deref()),
        (TextRunStatus::Error, Some("Provider refused"))
    );
    lab.start("next", lab.params("question")).await.unwrap();
    lab.runs.cancel("after-name").await.unwrap();
    let next = lab.until("next", finished).await;
    assert_eq!(
        (next.status, next.text.as_str()),
        (TextRunStatus::Done, "Finished")
    );
    assert_eq!(lab.text_runs_running().await, 0);
}

#[tokio::test]
async fn commit_and_pr_get_the_git_limit_and_every_run_a_text_model() {
    let claude = claude::harness();
    let harness = ScriptedHarness::new(Vec::new())
        .with_descriptor(claude.descriptor().clone())
        .with_text_runs(
            TextRunSpec {
                model_pick: Some(pick(claude)),
                ..spec()
            },
            answer("text"),
        );
    let lab = Lab::new(&harness).await;
    for (id, kind) in [("commit", "commit"), ("pr", "pr"), ("question", "question")] {
        lab.start(id, lab.params(kind)).await.unwrap();
        lab.until(id, finished).await;
    }
    let limits: Vec<(Duration, Option<String>)> = requests(&harness)
        .into_iter()
        .map(|request| (request.timeout, request.model))
        .collect();
    let haiku = Some("claude-haiku-5-5".to_owned());
    assert_eq!(
        limits,
        [
            (GIT_TEXT_TIMEOUT, haiku.clone()),
            (GIT_TEXT_TIMEOUT, haiku.clone()),
            (SPEC_TIMEOUT, haiku)
        ]
    );
}

#[test]
fn pi_text_models_require_a_provider_and_prefer_cheap_catalog_entries() {
    let pi = |native: &str, name: &str| AgentModel {
        id: format!("pi:{native}"),
        harness: pi::ID,
        name: name.into(),
        native_id: Some(native.into()),
        provider: None,
        settings: Vec::new(),
        context_window: None,
    };
    let pick = pick(pi::harness());
    let mut models = product();
    models.set(
        pi::ID,
        vec![
            pi("haiku", "Haiku"),
            pi("provider/large", "Large"),
            pi("provider/small", "FLASH"),
        ],
    );
    assert_eq!(
        catalog_text_model(&models, pi::ID, pick, None).as_deref(),
        Some("provider/small")
    );
    models.set(
        pi::ID,
        vec![
            pi("mini", "Mini"),
            pi("provider/large", "Large"),
            pi("other/large", "Large"),
        ],
    );
    assert_eq!(
        catalog_text_model(&models, pi::ID, pick, None).as_deref(),
        Some("provider/large")
    );
    models.set(pi::ID, vec![pi("nano", "Nano")]);
    assert_eq!(catalog_text_model(&models, pi::ID, pick, None), None);
}

#[test]
fn a_pi_text_model_comes_from_the_sessions_provider_and_whole_word_hints() {
    let pi = |native: &str, name: &str| AgentModel {
        id: format!("pi:{native}"),
        harness: pi::ID,
        name: name.into(),
        native_id: Some(native.into()),
        provider: native.split_once('/').map(|(provider, _)| ModelProvider {
            id: provider.to_owned(),
            name: provider.to_owned(),
        }),
        settings: Vec::new(),
        context_window: None,
    };
    let pick = pick(pi::harness());
    let mut models = product();
    models.set(
        pi::ID,
        vec![
            pi("vercel-ai-gateway/google/gemini-2.5-pro", "Gemini 2.5 Pro"),
            pi(
                "openrouter/aion-labs/aion-3.5-mini",
                "AionLabs: Aion 3.5 Mini",
            ),
            pi("openai-codex/gpt-5.6-sol", "GPT-5.6 Sol"),
            pi("openai-codex/gpt-6-luna", "GPT-6 Luna"),
        ],
    );
    assert_eq!(
        catalog_text_model(&models, pi::ID, pick, None).as_deref(),
        Some("openrouter/aion-labs/aion-3.5-mini")
    );
    let provider = model_provider(&models, pi::ID, "pi:openai-codex/gpt-6-astra");
    assert_eq!(provider.as_deref(), Some("openai-codex"));
    assert_eq!(
        catalog_text_model(&models, pi::ID, pick, provider.as_deref()).as_deref(),
        Some("openai-codex/gpt-6-luna")
    );
    assert_eq!(
        catalog_text_model(&models, pi::ID, pick, Some("vercel-ai-gateway")).as_deref(),
        Some("openrouter/aion-labs/aion-3.5-mini")
    );
}

#[tokio::test]
async fn a_text_run_without_a_session_keeps_to_the_harness_defaults_provider() {
    let lab = Lab::new(&scripted(Vec::new())).await;
    let pi_model = |native: &str, name: &str| AgentModel {
        id: format!("pi:{native}"),
        harness: pi::ID,
        name: name.into(),
        native_id: Some(native.into()),
        provider: None,
        settings: Vec::new(),
        context_window: None,
    };
    lab.runs.set_models(
        pi::ID,
        vec![
            pi_model(
                "openrouter/aion-labs/aion-3.5-mini",
                "AionLabs: Aion 3.5 Mini",
            ),
            pi_model("openai-codex/gpt-6-astra", "GPT-6 Astra"),
            pi_model("openai-codex/gpt-6-luna", "GPT-6 Luna"),
            pi_model(
                "vercel-ai-gateway/google/gemini-2.5-flash",
                "Gemini 2.5 Flash",
            ),
        ],
    );
    let spec = pi::harness().descriptor().text_runs.clone().unwrap();
    let pick = |session: Option<&str>| lab.runs.text_model(pi::ID, None, session, &spec);
    assert_eq!(
        pick(None).as_deref(),
        Some("openrouter/aion-labs/aion-3.5-mini")
    );
    lab.runs
        .set_default(pi::ID, "pi:openai-codex/gpt-6-astra".to_owned());
    assert_eq!(pick(None).as_deref(), Some("openai-codex/gpt-6-luna"));
    assert_eq!(
        pick(Some("pi:vercel-ai-gateway/google/gemini-2.5-pro")).as_deref(),
        Some("vercel-ai-gateway/google/gemini-2.5-flash")
    );
}

#[test]
fn the_text_model_comes_from_the_request_then_the_catalog_then_the_runner() {
    let (for_claude, for_codex, for_pi) = (
        pick(claude::harness()),
        pick(codex::harness()),
        pick(pi::harness()),
    );
    let mut models = product();
    assert_eq!(
        catalog_text_model(&models, claude::ID, for_claude, None).as_deref(),
        Some("claude-haiku-5-5")
    );
    models.set(
        claude::ID,
        vec![AgentModel {
            id: "claude:haiku".to_owned(),
            harness: claude::ID,
            name: "Haiku".to_owned(),
            native_id: Some("haiku".to_owned()),
            provider: None,
            settings: Vec::new(),
            context_window: None,
        }],
    );
    assert_eq!(
        catalog_text_model(&models, claude::ID, for_claude, None).as_deref(),
        Some("haiku")
    );
    assert_eq!(catalog_text_model(&models, pi::ID, for_pi, None), None);
    assert_eq!(
        catalog_text_model(&models, codex::ID, for_codex, None),
        None
    );
    let codex = |id: &str, name: &str| AgentModel {
        id: format!("codex:{id}"),
        harness: codex::ID,
        name: name.to_owned(),
        native_id: Some(id.to_owned()),
        provider: None,
        settings: Vec::new(),
        context_window: None,
    };
    models.set(
        codex::ID,
        vec![
            codex("gpt-5.6-sol", "GPT-5.6-Sol"),
            codex("gpt-5.6-luna", "GPT-5.6-Luna"),
            codex("gpt-6-luna-2", "GPT-6-Luna"),
        ],
    );
    assert_eq!(
        catalog_text_model(&models, codex::ID, for_codex, None).as_deref(),
        Some("gpt-6-luna-2")
    );
    assert_eq!(
        native_model_id(&product(), "claude:opus-5"),
        "claude-opus-5"
    );
    assert_eq!(
        native_model_id(&product(), "opencode:openai/fixture-model"),
        "openai/fixture-model"
    );
}

#[tokio::test]
async fn a_side_question_runs_on_its_thread_and_publishes_the_next_one() {
    let gate = Gate::default();
    let harness = scripted(vec![
        TextStep::Wait(gate.clone()),
        TextStep::Emit(TextRunSignal::Thread("side-thread".into())),
        TextStep::Emit(TextRunSignal::Event(HarnessEvent::ToolStarted {
            call_id: "1".into(),
            title: "Read".into(),
            kind: Some("read".into()),
            status: None,
            background: false,
            preview: None,
            paths: Vec::new(),
            agent_model: None,
        })),
        TextStep::Emit(delta("Answer")),
        TextStep::Return(Ok("Answer".to_owned())),
    ]);
    let lab = Lab::new(&harness).await;
    let params = TextRunParams {
        thread_id: Some("earlier".to_owned()),
        ..lab.params("question")
    };
    lab.start("side", params).await.unwrap();
    lab.until("side", running).await;
    gate.release();
    let threaded = lab
        .until("side", |view| view.provider_thread_id.is_some())
        .await;
    assert_eq!(threaded.provider_thread_id.as_deref(), Some("side-thread"));
    let done = lab.until("side", finished).await;
    assert_eq!(done.text, "Answer");
    let roles: Vec<&str> = done
        .blocks
        .iter()
        .map(|block| match &**block {
            Block::Tool(_) => "tool",
            Block::Assistant(_) => "assistant",
            _ => "other",
        })
        .collect();
    assert_eq!(roles, ["tool", "assistant"]);
    let [request] = &requests(&harness)[..] else {
        panic!("one run");
    };
    assert_eq!(
        (request.thread.as_deref(), request.ephemeral),
        (Some("earlier"), false)
    );
}

#[tokio::test(start_paused = true)]
async fn streamed_output_is_batched() {
    let gate = Gate::default();
    let harness = scripted(vec![
        TextStep::Emit(delta("Hel")),
        TextStep::Emit(delta("lo")),
        TextStep::Wait(gate.clone()),
        TextStep::Return(Ok("Hello".to_owned())),
    ]);
    let lab = Lab::new(&harness).await;
    lab.start("batch", lab.params("question")).await.unwrap();
    let mut published = lab.runs.watch("batch").unwrap();
    let streamed = loop {
        published.changed().await.unwrap();
        let item = published.borrow_and_update().clone();
        if !view_of(&item).text.is_empty() {
            break item;
        }
    };
    assert_eq!(
        (view_of(&streamed).text.as_str(), streamed.cursor.as_str()),
        ("Hello", "2")
    );
    gate.release();
    lab.until("batch", finished).await;
}

#[tokio::test]
async fn bad_folders_runnerless_harnesses_and_a_stop_are_refused() {
    let harness = scripted(vec![TextStep::Wait(Gate::default())]);
    let lab = Lab::new(&harness).await;
    let file = lab.dir.path().join("file");
    std::fs::write(&file, "").unwrap();
    let missing = lab.dir.path().join("missing");
    for (cwd, code) in [
        ("relative".to_owned(), ErrorCode::BadRequest),
        (missing.to_string_lossy().into_owned(), ErrorCode::NotFound),
        (file.to_string_lossy().into_owned(), ErrorCode::BadRequest),
    ] {
        let params = TextRunParams {
            cwd: cwd.clone(),
            ..lab.params("question")
        };
        let refused = lab.start("bad", params).await.unwrap_err();
        assert_eq!(refused.code, code, "{cwd}");
    }
    let pi = TextRunParams {
        harness: pi::ID,
        ..lab.params("question")
    };
    let refused = lab.start("pi", pi).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::Unsupported);
    let unregistered = TextRunParams {
        harness: opencode::ID,
        ..lab.params("question")
    };
    let refused = lab.start("opencode", unregistered).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::BadRequest);
    lab.start("running", lab.params("question")).await.unwrap();
    lab.until("running", running).await;
    lab.start("queued", lab.params("title")).await.unwrap();
    lab.runs.close().await;
    for id in ["running", "queued"] {
        assert_eq!(lab.view(id).error.as_deref(), Some(CANCELLED), "{id}");
    }
    assert_eq!(lab.text_runs_running().await, 0);
    let refused = lab.start("late", lab.params("question")).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::Unavailable);
}
