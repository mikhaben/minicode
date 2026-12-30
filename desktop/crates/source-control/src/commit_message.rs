use std::rc::Rc;

use gpui::AsyncApp;
use minicode_app_client::rules::git_rules::text::{
    CommitPromptInput, build_commit_message_prompt, format_commit_message, parse_commit_message,
};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::git::{GitCwdParams, GitStagedContextMethod};

use super::actions::{TextRunTicket, run_text};
use minicode_app_core::machine::Machine;

pub(super) async fn generate(
    machine: Machine,
    harness: HarnessId,
    cwd: String,
    ticket: Rc<TextRunTicket>,
    cx: &mut AsyncApp,
) -> Result<String, String> {
    let staged = cx
        .update(|cx| {
            machine.request::<GitStagedContextMethod>(GitCwdParams { cwd: cwd.clone() }, cx)
        })
        .await
        .map_err(|error| error.to_string())?;
    let prompt = build_commit_message_prompt(&CommitPromptInput {
        branch: staged.branch.as_deref(),
        staged_summary: &staged.summary,
        staged_patch: &staged.patch,
    });
    let text = run_text(machine, harness, cwd, "commit", prompt, ticket, cx).await?;
    match parse_commit_message(&text) {
        Some(message) => Ok(format_commit_message(&message)),
        None => {
            let snippet: String = text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(240)
                .collect();
            Err(if snippet.is_empty() {
                "Could not generate a commit message. The model returned no text.".to_owned()
            } else {
                format!("Could not generate a commit message. Model replied: {snippet}")
            })
        }
    }
}
