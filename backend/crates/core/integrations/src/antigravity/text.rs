use async_trait::async_trait;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::session;
use minicode_harness::api::{
    HarnessError, OpenRequest, OpenedSession, TextRunRequest, TextRunSignal, TextRunner, TurnConfig,
};
use minicode_harness::shared::text_run;
use minicode_kernel::SessionId;
use minicode_protocol::sessions::RuntimeMode;

pub(super) struct AntigravityText;

#[async_trait]
impl TextRunner for AntigravityText {
    async fn run(
        &self,
        req: TextRunRequest,
        signals: mpsc::Sender<TextRunSignal>,
    ) -> Result<String, HarnessError> {
        let stop = req.cancel.child_token();
        text_run::bounded(
            req.timeout,
            &stop,
            "Antigravity's text run",
            run_once(req, &stop, &signals),
        )
        .await
    }
}

async fn run_once(
    req: TextRunRequest,
    stop: &CancellationToken,
    out: &mpsc::Sender<TextRunSignal>,
) -> Result<String, HarnessError> {
    let config = TurnConfig {
        model: req.model,
        model_settings: req.settings,
        runtime_mode: RuntimeMode::FullAccess,
    };
    let open = OpenRequest {
        cwd: req.cwd,
        binary: req.binary,
        env: req.env,
        config: config.clone(),
        instructions: None,
        objectives_delivered: None,
        account: req.account,
        grant: None,
        resume: None,
        fork_from: None,
        resume_empty: false,
        new_session_id: None,
        resume_required: false,
        restore: None,
        media: None,
        edits: None,
        user_hooks: false,
        disable_builtin_subagents: true,
        session_id: SessionId("antigravity-text".into()),
        terminate: stop.clone(),
        guard: req.guard,
        state_dir: req.state_dir,
        reconnect_delay: None,
    };
    let OpenedSession {
        session,
        mut signals,
        ..
    } = session::open(open, Default::default(), Default::default()).await?;
    text_run::one_turn(
        session.as_ref(),
        &mut signals,
        req.prompt,
        config,
        out,
        false,
        |text| async move {
            if text.trim().is_empty() {
                Err(HarnessError::Failed {
                    message: "Antigravity returned no text".into(),
                })
            } else {
                Ok(text.trim().to_owned())
            }
        },
    )
    .await
}
