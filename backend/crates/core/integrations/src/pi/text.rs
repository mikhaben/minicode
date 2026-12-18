use async_trait::async_trait;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::extension::MODE_ENV;
use super::session::{self, Launched, Opened, Opening, Spawner};
use minicode_harness::api::{
    HarnessError, InPlaceFields, TextRunRequest, TextRunSignal, TextRunner, TurnConfig,
};
use minicode_harness::shared::text_run;
use minicode_protocol::sessions::RuntimeMode;

pub(super) struct PiText;

#[async_trait]
impl TextRunner for PiText {
    async fn run(
        &self,
        req: TextRunRequest,
        signals: mpsc::Sender<TextRunSignal>,
    ) -> Result<String, HarnessError> {
        let config = TurnConfig {
            model: req.model,
            model_settings: req.settings,
            runtime_mode: RuntimeMode::FullAccess,
        };
        let mut env = req.env;
        env.0.remove(std::ffi::OsStr::new(MODE_ENV));
        let spawner = Spawner {
            cwd: req.cwd,
            binary: req.binary,
            env,
            guard: req.guard,
            state_dir: req.state_dir,
            isolated: true,
            in_place: InPlaceFields::default(),
            edits: None,
        };
        let stop = req.cancel.child_token();
        text_run::bounded(
            req.timeout,
            &stop,
            "Pi's text run",
            run_once(spawner, config, req.prompt, &stop, &signals),
        )
        .await
    }
}

async fn run_once(
    spawner: Spawner,
    config: TurnConfig,
    prompt: String,
    stop: &CancellationToken,
    out: &mpsc::Sender<TextRunSignal>,
) -> Result<String, HarnessError> {
    let opening = Opening {
        objectives_delivered: None,
        terminate: stop,
        launched: Launched {
            config: config.clone(),
            instructions: None,
        },
        resume: None,
        resume_empty: false,
        resume_required: false,
    };
    let Opened {
        session,
        mut signals,
        ..
    } = session::open(spawner, opening).await?;
    text_run::one_turn(
        session.as_ref(),
        &mut signals,
        prompt,
        config,
        out,
        false,
        |text| {
            let session = &session;
            async move {
                let text = text.trim().to_owned();
                if text.is_empty() {
                    session
                        .last_assistant_text()
                        .await
                        .ok_or_else(|| HarnessError::Failed {
                            message: "Pi returned empty output.".into(),
                        })
                } else {
                    Ok(text)
                }
            }
        },
    )
    .await
}
