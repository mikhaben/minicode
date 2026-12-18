use std::pin::pin;

use async_trait::async_trait;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::api::{Generation, describe, session_id};
use super::catalog::chosen_variant;
use super::protocol::ModelSlug;
use super::server;
use super::v2::V2;
use minicode_harness::api::{
    HarnessError, HarnessEvent, TextRunRequest, TextRunSignal, TextRunner, is_auth_failure,
};
use minicode_harness::shared::http_sse::HttpError;
use minicode_harness::shared::jsonl::{HARNESS_LINE_BYTES, LineReader};
use minicode_harness::shared::text_run;

pub(super) struct OpenCodeText;

#[async_trait]
impl TextRunner for OpenCodeText {
    async fn run(
        &self,
        req: TextRunRequest,
        signals: mpsc::Sender<TextRunSignal>,
    ) -> Result<String, HarnessError> {
        let stop = req.cancel.child_token();
        text_run::bounded(
            req.timeout,
            &stop,
            "OpenCode's text run",
            run_once(&req, &stop, &signals),
        )
        .await
    }
}

fn text_model(requested: Option<&str>) -> Option<ModelSlug> {
    let selected = requested
        .map(str::trim)
        .map(|model| model.strip_prefix("opencode:").unwrap_or(model))
        .filter(|model| !model.is_empty())?;
    Some(ModelSlug::parse(selected).unwrap_or_else(|| ModelSlug {
        provider: "opencode".into(),
        model: selected.to_owned(),
    }))
}

fn text_agent(req: &TextRunRequest) -> String {
    req.settings
        .get("agent")
        .map(|agent| agent.trim())
        .filter(|agent| !agent.is_empty())
        .unwrap_or("build")
        .to_owned()
}

async fn run_once(
    req: &TextRunRequest,
    stop: &CancellationToken,
    signals: &mpsc::Sender<TextRunSignal>,
) -> Result<String, HarnessError> {
    tokio::select! {
        biased;
        () = stop.cancelled() => return Err(HarnessError::Cancelled),
        checked = server::require_v2(&req.binary, &req.env, &req.guard) => checked?,
    }
    let started = tokio::select! {
        biased;
        () = stop.cancelled() => return Err(HarnessError::Cancelled),
        started = server::start(&req.binary, &req.cwd, &req.env, &req.guard) => started,
    };
    let mut server = started?;
    let client = V2::new(server.http.clone(), req.cwd.clone(), false);
    let body = Generation {
        session: String::new(),
        model: text_model(req.model.as_deref()),
        agent: text_agent(req),
        variant: chosen_variant(req.settings.get("variant").map(String::as_str)),
        prompt: req.prompt.clone(),
    };
    let mut temporary = None;
    let mut stdout = LineReader::new(&mut server.child.stdout, HARNESS_LINE_BYTES);
    let mut stderr = LineReader::new(&mut server.child.stderr, HARNESS_LINE_BYTES);
    let (mut out_open, mut err_open) = (true, true);
    let outcome = {
        let mut work = pin!(prompt(&client, body, req, stop, signals, &mut temporary));
        loop {
            tokio::select! {
                biased;
                outcome = &mut work => break outcome,
                line = stdout.next_line(), if out_open => if !matches!(line, Ok(Some(_))) {
                    out_open = false;
                },
                line = stderr.next_line(), if err_open => if !matches!(line, Ok(Some(_))) {
                    err_open = false;
                },
            }
        }
    };
    if let Some(id) = temporary {
        let api = &client;
        if api.abort(&id).await.is_err() {
            tracing::warn!(
                event = "harness.text_session_abort_unconfirmed",
                subsystem = "opencode"
            );
        }
        match api.delete_session(&id).await {
            Ok(()) | Err(HttpError::Status { status: 404, .. }) => {}
            Err(_) => tracing::warn!(
                event = "harness.text_session_delete_unconfirmed",
                subsystem = "opencode"
            ),
        }
    }
    server.child.terminate().await;
    outcome
}

async fn prompt(
    client: &V2,
    mut body: Generation,
    req: &TextRunRequest,
    stop: &CancellationToken,
    signals: &mpsc::Sender<TextRunSignal>,
    temporary: &mut Option<String>,
) -> Result<String, HarnessError> {
    let failed = |message: String| {
        if is_auth_failure(&message) {
            HarnessError::NotAuthenticated { hint: message }
        } else {
            HarnessError::Failed { message }
        }
    };
    let api = client;
    tokio::select! {
        biased;
        () = stop.cancelled() => return Err(HarnessError::Cancelled),
        result = api.require_auth() => result.map_err(failed)?,
    }
    if stop.is_cancelled() {
        return Err(HarnessError::Cancelled);
    }
    let created = api.create_session().await.map_err(|e| {
        tracing::warn!(
            event = "harness.text_session_creation_unconfirmed",
            subsystem = "opencode"
        );
        failed(format!(
            "OpenCode could not create a session: {}",
            describe(&e)
        ))
    })?;
    body.session = session_id(&created)
        .ok_or_else(|| failed("OpenCode session response has no id.".into()))?;
    *temporary = Some(body.session.clone());
    let generation = async {
        let text = client.generate(&body, req.timeout).await.map_err(failed)?;
        let event = HarnessEvent::MessageDelta { text: text.clone() };
        let _ = signals.send(TextRunSignal::Event(event)).await;
        Ok(text)
    };
    tokio::select! {
        biased;
        () = stop.cancelled() => Err(HarnessError::Cancelled),
        result = generation => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_runs_model_is_its_own_or_opencodes_default() {
        assert_eq!(text_model(None), None);
        assert_eq!(text_model(Some(" ")), None);
        assert_eq!(
            text_model(Some("opencode:openai/gpt-5")),
            Some(ModelSlug {
                provider: "openai".into(),
                model: "gpt-5".into()
            })
        );
        assert_eq!(
            text_model(Some("big-pickle")),
            Some(ModelSlug {
                provider: "opencode".into(),
                model: "big-pickle".into()
            })
        );
    }
}
