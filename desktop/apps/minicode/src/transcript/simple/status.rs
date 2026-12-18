use minicode_app_client::rules::activity::{ActivityKind, activity_step};
use minicode_app_client::rules::turn_items::tool_call_state;
use minicode_app_client::rules::work_status::CallState;
use minicode_connection::minicode_protocol::sessions::NoticeKind;

use super::{AgentTurnView, Block, TurnViewState, WorkStatus, background_wait_status};

const COMPACTING_WORD: &str = "Compacting context\u{2026}";
const WORKING_WORD: &str = "Working…";

pub(super) fn uses_working_orb(block: &Block) -> bool {
    match block {
        Block::Assistant(assistant) => !assistant.streaming,
        Block::Tool(tool) if !tool.background => {
            tool.kind.as_deref() == Some("wait")
                || (tool.status.is_some() && tool_call_state(block) != CallState::Pending)
        }
        _ => false,
    }
}

fn system_activity(text: &str) -> Option<(&'static str, &'static str)> {
    let text = text.trim().to_ascii_lowercase();
    if text.starts_with("compacting") {
        Some(("compacting", COMPACTING_WORD))
    } else if text.starts_with("retrying") {
        Some(("retry", "Retrying\u{2026}"))
    } else if text.starts_with("rate limit") || text.starts_with("rate-limit") {
        Some(("limit", "Rate limited\u{2026}"))
    } else {
        None
    }
}

pub(in crate::transcript) fn live_status(
    turn: &AgentTurnView,
    mut status: WorkStatus,
) -> WorkStatus {
    if turn.state != TurnViewState::Running
        || status.key.starts_with("approval:")
        || status.key == "question"
    {
        return status;
    }
    let blocks = turn.work_blocks();
    if let Some(block) = blocks.last() {
        let signal = match block.as_ref() {
            Block::System(system) if system.question_answer.is_some() => None,
            Block::System(system)
                if system.notice == Some(NoticeKind::Error)
                    || system.auth_required
                    || system.start_timed_out =>
            {
                Some(("error", "Error\u{2026}"))
            }
            Block::System(system) => system_activity(&system.text),
            Block::Image(_) => Some(("image", "Viewing image\u{2026}")),
            Block::Tasks(_) => Some(("tasks", "Updating tasks\u{2026}")),
            Block::Tool(tool)
                if tool.kind.as_deref() == Some("tasks") && uses_working_orb(block) =>
            {
                status.key = block.id().to_owned();
                None
            }
            Block::Tool(tool) if tool.kind.as_deref() == Some("tasks") => {
                Some(("tasks", "Updating tasks\u{2026}"))
            }
            Block::User(_)
            | Block::Assistant(_)
            | Block::Reasoning(_)
            | Block::Tool(_)
            | Block::Approval(_)
            | Block::Visual(_)
            | Block::Unknown(_) => None,
        };
        if let Some((key, word)) = signal {
            status.key = format!("{key}:{}", block.id());
            status.label = word.to_owned();
            status.wave = true;
            return status;
        }
    }
    if turn.compact {
        status.key = "compacting".to_owned();
        status.label = COMPACTING_WORD.to_owned();
    } else if turn.retry.is_some() {
        status.key = "retry".to_owned();
        status.label = "Retrying\u{2026}".to_owned();
    } else if let Some(block) = blocks.iter().find(|block| block.id() == status.key) {
        if matches!(block.as_ref(), Block::Tool(tool) if tool.kind.as_deref() == Some("wait")) {
            return status;
        }
        if uses_working_orb(block) {
            if let Some(background) = &turn.background {
                return background_wait_status(background);
            }
            status.label = WORKING_WORD.to_owned();
            return status;
        }
        status.label = match block.as_ref() {
            Block::Assistant(_) => "Writing\u{2026}",
            Block::Reasoning(_) => "Thinking\u{2026}",
            Block::Tool(tool) if tool.background => "Running in background\u{2026}",
            Block::Tool(tool) if tool.kind.as_deref() == Some("tasks") => "Updating tasks\u{2026}",
            Block::Tool(tool)
                if tool
                    .kind
                    .as_deref()
                    .is_some_and(|kind| matches!(kind, "image" | "view_image" | "open_image")) =>
            {
                "Viewing image\u{2026}"
            }
            Block::Tool(tool) => match activity_step(block, true).map(|step| step.kind) {
                Some(ActivityKind::Read) => "Reading file\u{2026}",
                Some(ActivityKind::Search) => "Exploring project\u{2026}",
                Some(ActivityKind::Edit) => "Editing file\u{2026}",
                Some(ActivityKind::Run) => "Running command\u{2026}",
                Some(ActivityKind::Web) => "Searching the web\u{2026}",
                Some(ActivityKind::Agent) => "Running agent\u{2026}",
                Some(ActivityKind::Other) => {
                    return WorkStatus {
                        label: format!("Using {}\u{2026}", tool.title),
                        ..status
                    };
                }
                Some(ActivityKind::Thinking) | None => "Thinking\u{2026}",
            },
            Block::User(_)
            | Block::Image(_)
            | Block::Approval(_)
            | Block::Tasks(_)
            | Block::System(_)
            | Block::Visual(_)
            | Block::Unknown(_) => return status,
        }
        .to_owned();
    }
    status
}
