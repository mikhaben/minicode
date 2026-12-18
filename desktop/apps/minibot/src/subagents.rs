use minicode_app_client::rules::subagents::subagent_model_name;
use minicode_connection::minicode_protocol::sessions::{AgentStep, AgentStepKind};
use minicode_kernel::js_trim;
use minicode_minibot_logic::rules::subagents::{SubagentPanel, SubagentRow};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepLine {
    Said {
        id: String,
        text: String,
        now: bool,
    },
    Tool {
        id: String,
        text: String,
        tool_kind: Option<String>,
        failed: bool,
        now: bool,
    },
}

pub fn step_lines(steps: &[AgentStep], live: bool) -> Vec<StepLine> {
    let shown: Vec<&AgentStep> = steps
        .iter()
        .filter(|step| {
            step.kind == AgentStepKind::Tool
                || (step.kind == AgentStepKind::Message && !js_trim(&step.text).is_empty())
        })
        .collect();
    let last = shown.len().saturating_sub(1);
    shown
        .into_iter()
        .enumerate()
        .map(|(index, step)| {
            let now = live && index == last;
            if step.kind == AgentStepKind::Message {
                StepLine::Said {
                    id: step.id.clone(),
                    text: js_trim(&step.text).to_owned(),
                    now,
                }
            } else {
                StepLine::Tool {
                    id: step.id.clone(),
                    text: step.text.clone(),
                    tool_kind: step.tool_kind.clone(),
                    failed: step.status.as_deref() == Some("failed"),
                    now,
                }
            }
        })
        .collect()
}

pub fn listed_rows(panel: &SubagentPanel) -> Vec<&SubagentRow> {
    panel.agents.iter().chain(&panel.builtin).collect()
}

pub fn opened_row<'a>(panel: &'a SubagentPanel, id: &str) -> Option<&'a SubagentRow> {
    panel
        .children
        .iter()
        .filter(|row| {
            !matches!(
                row.kind,
                minicode_minibot_logic::rules::subagents::SubagentKind::Agent { deleted: true, .. }
            )
        })
        .chain(&panel.builtin)
        .chain(&panel.earlier)
        .find(|row| row.id == id)
}

pub fn runtime_model(harness: &str, model: Option<&str>) -> Option<String> {
    let bare = model.map(|model| {
        model
            .strip_prefix(harness)
            .and_then(|rest| rest.strip_prefix(':'))
            .unwrap_or(model)
    });
    subagent_model_name(bare, &[])
}

pub fn effort_word(effort: &str) -> String {
    let mut chars = effort.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

pub fn main_face(
    home_id: Option<&str>,
    profile: Option<&minicode_connection::minicode_protocol::minibot::MinibotProfile>,
) -> minicode_minibot_logic::rules::subagents::MainFace {
    minicode_minibot_logic::rules::subagents::MainFace {
        session_id: home_id.map(str::to_owned),
        shape: profile.map(|profile| profile.shape.clone()),
        color: profile.and_then(|profile| {
            minicode_theme::FACE_COLORS
                .iter()
                .position(|color| format!("#{color:06X}").eq_ignore_ascii_case(&profile.color))
        }),
    }
}

pub fn subagents_by_turn(
    panel: &SubagentPanel,
) -> std::collections::HashMap<String, Vec<SubagentRow>> {
    let mut by_turn: std::collections::HashMap<String, Vec<SubagentRow>> =
        std::collections::HashMap::new();
    for row in listed_rows(panel).into_iter().chain(&panel.earlier) {
        if let Some(turn) = &row.turn_id {
            by_turn.entry(turn.clone()).or_default().push(row.clone());
        }
    }
    by_turn
}

pub fn receipt_run(panel: &SubagentPanel, session_id: &str) -> Option<String> {
    let deleted = panel.children.iter().any(|row| {
        matches!(
            &row.kind,
            minicode_minibot_logic::rules::subagents::SubagentKind::Agent {
                session_id: child,
                deleted: true,
                ..
            } if child == session_id
        )
    });
    (!deleted).then(|| format!("agent:{session_id}"))
}

pub fn reported_receipt(
    home: &minicode_connection::minicode_protocol::sessions::HostSession,
    sender: &str,
) -> Option<String> {
    use minicode_connection::minicode_protocol::sessions::{AgentMessageKind, Block};
    home.session
        .blocks
        .iter()
        .rev()
        .find_map(|block| match block.as_ref() {
            Block::User(user)
                if user.agent_messages.iter().any(|message| {
                    message.from == sender && message.kind == AgentMessageKind::Outcome
                }) =>
            {
                Some(user.id.clone())
            }
            _ => None,
        })
}
