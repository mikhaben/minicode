use minicode_kernel::LogCause;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::NamingDeps;
use minicode_kernel::SessionId;
use minicode_sessions::api::{TextPrompt, TextRuns};
use minicode_sessions::ports::NamingRequest;
use minicode_transcript::session_title::{
    GeneratedSessionTitle, build_thread_title_prompt, parse_generated_session_title,
};

const TITLE_TIMEOUT: Duration = Duration::from_secs(45);

pub(super) async fn name(deps: Arc<NamingDeps>, request: NamingRequest) {
    let cwd = PathBuf::from(&request.cwd);
    let generated = generate(deps.sessions.text_runs(), &request, &cwd).await;
    let hint = generated.as_ref().and_then(|named| named.work_item);
    let linked = deps.forges.link(&request.message, &cwd, hint).await;
    if generated.is_none() && linked.is_none() {
        return;
    }
    let id = SessionId(request.session_id.clone());
    let title = generated.map(|named| named.title);
    if let Err(error) = deps
        .sessions
        .apply_generated_title(&id, request.expected_title, title, linked)
        .await
    {
        tracing::debug!(
            error_kind = %error.cause(),
            event = "naming.title",
            subsystem = "naming",
            outcome = "error",
            session = %request.session_id,
            "the generated title wasn't applied: {error}"
        );
    }
}

async fn generate(
    runs: &TextRuns,
    request: &NamingRequest,
    cwd: &Path,
) -> Option<GeneratedSessionTitle> {
    let prompt = TextPrompt {
        cwd: cwd.to_owned(),
        prompt: build_thread_title_prompt(&request.message),
        timeout: Some(TITLE_TIMEOUT),
        session_model: Some(request.model.clone()),
    };
    let label = format!("title:{}", request.session_id);
    match runs.prompt(request.harness, label, prompt).await {
        Ok(reply) => parse_generated_session_title(&reply, &request.message),
        Err(error) => {
            tracing::debug!(
                error_kind = %error.cause(),
                event = "naming.title",
                subsystem = "naming",
                outcome = "error",
                session = %request.session_id,
                "no generated title: {error}"
            );
            None
        }
    }
}
