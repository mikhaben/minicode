use async_trait::async_trait;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::account::CodexAccountEnv;
use super::protocol::EFFORT;
use super::session::{self, Opening, Thread};
use super::{CodexTimings, TEXT_RUN_MODEL};
use minicode_harness::api::{
    AccountEnv, HarnessError, OpenedSession, TextRunRequest, TextRunSignal, TextRunner, TurnConfig,
};
use minicode_harness::shared::text_run;
use minicode_protocol::sessions::RuntimeMode;

const TEXT_RUN_EFFORT: &str = "low";

pub(super) struct CodexText {
    pub(super) timings: CodexTimings,
}

#[async_trait]
impl TextRunner for CodexText {
    async fn run(
        &self,
        req: TextRunRequest,
        signals: mpsc::Sender<TextRunSignal>,
    ) -> Result<String, HarnessError> {
        let mut settings = req.settings;
        settings
            .entry(EFFORT.to_owned())
            .or_insert_with(|| TEXT_RUN_EFFORT.to_owned());
        let config = TurnConfig {
            model: Some(req.model.unwrap_or_else(|| TEXT_RUN_MODEL.to_owned())),
            model_settings: settings,
            runtime_mode: RuntimeMode::Supervised,
        };
        let mut env = req.env;
        CodexAccountEnv.apply(req.account.as_ref(), &mut env);
        let stop = req.cancel.child_token();
        let opening = Opening {
            usage: req
                .account
                .as_ref()
                .and_then(|account| account.usage.clone()),
            objectives_delivered: None,
            cwd: req.cwd,
            binary: req.binary,
            env,
            guard: req.guard,
            terminate: stop.clone(),
            config: config.clone(),
            controls_agents: false,
            disable_subagents: false,
            thread: req.thread.map_or(Thread::Start, Thread::Resume),
            resume_required: false,
            resume_empty: false,
            text_run: true,
            ephemeral: req.ephemeral,
            media: None,
            edits: None,
            state_dir: std::path::PathBuf::new(),
            timings: self.timings,
        };
        text_run::bounded(
            req.timeout,
            &stop,
            "Codex's text run",
            run_once(opening, config, req.prompt, &stop, &signals),
        )
        .await
    }
}

async fn run_once(
    opening: Opening,
    config: TurnConfig,
    prompt: String,
    stop: &CancellationToken,
    out: &mpsc::Sender<TextRunSignal>,
) -> Result<String, HarnessError> {
    if stop.is_cancelled() {
        return Err(HarnessError::Cancelled);
    }
    let OpenedSession {
        session,
        mut signals,
        ..
    } = session::open(opening).await?;
    text_run::one_turn(
        session.as_ref(),
        &mut signals,
        prompt,
        config,
        out,
        true,
        |text| async { Ok(text) },
    )
    .await
}
