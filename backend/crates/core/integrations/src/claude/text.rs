use async_trait::async_trait;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::account::ClaudeAccountEnv;
use super::session::{self, Opening, Spawner};
use super::{config_dir, fresh_session_id, transcript_dir};
use minicode_harness::api::{
    AccountEnv, HarnessError, InPlaceFields, OpenedSession, TextRunRequest, TextRunSignal,
    TextRunner, TurnConfig,
};
use minicode_harness::shared::text_run;
use minicode_protocol::sessions::RuntimeMode;

pub(super) struct ClaudeText;

#[async_trait]
impl TextRunner for ClaudeText {
    async fn run(
        &self,
        req: TextRunRequest,
        signals: mpsc::Sender<TextRunSignal>,
    ) -> Result<String, HarnessError> {
        let config = TurnConfig {
            model: req.model,
            model_settings: req.settings,
            runtime_mode: RuntimeMode::Supervised,
        };
        let mut env = req.env;
        ClaudeAccountEnv.apply(req.account.as_ref(), &mut env);
        let spawner = Spawner {
            usage: req
                .account
                .as_ref()
                .and_then(|account| account.usage.clone()),
            objectives_file: None,
            config_dir: config_dir(&env),
            transcripts: transcript_dir(&env, &req.cwd),
            cwd: req.cwd,
            binary: req.binary,
            env,
            guard: req.guard,
            user_hooks: false,
            disable_subagents: false,
            isolated: true,
            in_place: InPlaceFields::default(),
            agent_socket: None,
            edits: None,
        };
        let stop = req.cancel.child_token();
        text_run::bounded(
            req.timeout,
            &stop,
            "Claude Code's text run",
            run_once(spawner, &config, req.prompt, &stop, &signals),
        )
        .await
    }
}

async fn run_once(
    spawner: Spawner,
    config: &TurnConfig,
    prompt: String,
    stop: &CancellationToken,
    out: &mpsc::Sender<TextRunSignal>,
) -> Result<String, HarnessError> {
    let opening = Opening {
        objectives_delivered: None,
        terminate: stop,
        config,
        instructions: None,
        resume_required: false,
        restore: None,
    };
    let OpenedSession {
        session,
        mut signals,
        ..
    } = session::open(spawner, opening, &fresh_session_id(), false).await?;
    text_run::one_turn(
        session.as_ref(),
        &mut signals,
        prompt,
        config.clone(),
        out,
        false,
        |text| async move {
            if text.trim().is_empty() {
                Err(HarnessError::Failed {
                    message: "Claude Code returned no text".into(),
                })
            } else {
                Ok(text.trim().to_owned())
            }
        },
    )
    .await
}
