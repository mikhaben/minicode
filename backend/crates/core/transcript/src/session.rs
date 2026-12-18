use std::sync::Arc;

use minicode_display::session_title::format_session_title;
use minicode_protocol::HarnessId;
use minicode_protocol::sessions::{
    ApprovalBlock, Attachment, Block, PendingQuestion, Session, SessionAttention,
    SessionAttentionKind, ToolApproval, ToolBlock,
};

const MAX_PROMPT_TITLE_CHARS: usize = 72;

const MAX_ATTENTION_TITLE_CHARS: usize = 200;

const FLUENT_INFO_ICON: char = '\u{e946}';

pub fn title_from_prompt(prompt: &str, harness: HarnessId, attachments: &[Attachment]) -> String {
    let mut line = prompt
        .trim_start()
        .chars()
        .take_while(|ch| *ch != '\n')
        .filter(|ch| *ch != FLUENT_INFO_ICON)
        .skip_while(|ch| ch.is_whitespace());
    let head: String = line.by_ref().take(MAX_PROMPT_TITLE_CHARS).collect();
    if line.any(|ch| !ch.is_whitespace()) {
        let cut: String = head.chars().take(MAX_PROMPT_TITLE_CHARS - 1).collect();
        return format_session_title(harness, &format!("{cut}…"));
    }
    let seed = match head.trim_end() {
        "" => attachments
            .iter()
            .map(|file| file.name.as_str())
            .filter(|name| !name.is_empty())
            .take(3)
            .collect::<Vec<_>>()
            .join(", "),
        text => text.to_owned(),
    };
    if seed.is_empty() {
        return harness.as_str().to_owned();
    }
    let short = match seed.char_indices().nth(MAX_PROMPT_TITLE_CHARS) {
        Some(_) => {
            let cut: String = seed.chars().take(MAX_PROMPT_TITLE_CHARS - 1).collect();
            format!("{cut}…")
        }
        None => seed,
    };
    format_session_title(harness, &short)
}

pub fn can_replace_session_title(
    current: &str,
    harness: HarnessId,
    product: &str,
    seed: &str,
) -> bool {
    current == seed || current == harness.as_str() || current == product
}

pub(crate) fn has_pending_approval(blocks: &[Arc<Block>]) -> bool {
    blocks.iter().any(|block| {
        matches!(
            &**block,
            Block::Tool(ToolBlock {
                approval: Some(ToolApproval { decided: None, .. }),
                ..
            }) | Block::Approval(ApprovalBlock { decided: None, .. })
        )
    })
}

pub fn session_needs_input(session: &Session) -> bool {
    has_pending_approval(&session.blocks) || session.pending_question.is_some()
}

pub fn session_attention(session: &Session) -> Option<SessionAttention> {
    let approval = session.blocks.iter().find_map(|block| match &**block {
        Block::Tool(ToolBlock {
            title,
            approval: Some(ToolApproval { decided: None, .. }),
            ..
        }) => Some(title.as_str()),
        Block::Approval(ApprovalBlock {
            text,
            decided: None,
            ..
        }) => Some(text.as_str()),
        _ => None,
    });
    let (kind, title) = match (approval, &session.pending_question) {
        (Some(title), _) => (SessionAttentionKind::Approval, title),
        (None, Some(question)) => (SessionAttentionKind::Question, question_title(question)),
        (None, None) => return None,
    };
    Some(SessionAttention {
        kind,
        title: attention_title(title),
    })
}

fn question_title(question: &PendingQuestion) -> &str {
    let first = question.questions.first();
    [
        question.title.as_deref(),
        first.and_then(|first| first.header.as_deref()),
        first.map(|first| first.prompt.as_str()),
    ]
    .into_iter()
    .flatten()
    .find(|text| !text.trim().is_empty())
    .unwrap_or("")
}

pub fn attention_title(text: &str) -> String {
    let text = text.trim();
    match text.char_indices().nth(MAX_ATTENTION_TITLE_CHARS) {
        Some(_) => {
            let cut: String = text.chars().take(MAX_ATTENTION_TITLE_CHARS - 1).collect();
            format!("{cut}…")
        }
        None => text.to_owned(),
    }
}

#[cfg(test)]
pub(crate) fn test_session(harness: HarnessId, cwd: &str, blocks: Vec<Block>) -> Session {
    Session {
        id: "s".into(),
        harness,
        model: String::new(),
        model_settings: std::collections::BTreeMap::new(),
        runtime_mode: minicode_protocol::sessions::RuntimeMode::Supervised,
        title: harness.as_str().into(),
        cwd: cwd.into(),
        busy: false,
        background_tasks: Vec::new(),
        background_agents: 0,
        native_agents: Vec::new(),
        provider_retry: None,
        pending_agent_messages: Vec::new(),
        queued_messages: Vec::new(),
        sending: Vec::new(),
        queue_status: None,
        queue_pause: None,
        uncertain_queue_ids: Vec::new(),
        editing_queued_message_id: None,
        usage_limit: None,
        provider_session_id: None,
        provider_transcript: None,
        handoff: None,
        context: None,
        linked_work_item: None,
        pending_question: None,
        branch: None,
        worktree_cwd: None,
        workspace_mode: None,
        worktree_base: None,
        worktree_removed: false,
        automation_id: None,
        inbox_ask: None,
        blocks: blocks.into_iter().map(Arc::new).collect(),
        parent_session_id: None,
        fallback_disabled: false,
        fallback_models: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use minicode_integrations::{claude, codex, opencode, pi};

    use super::*;
    use minicode_protocol::sessions::{
        ApprovalDecision, AttachmentKind, RequestId, SystemBlock, UserQuestion,
    };

    fn attachment(name: &str) -> Attachment {
        Attachment {
            blob_id: Some("b".into()),
            path: None,
            name: name.into(),
            mime_type: "image/png".into(),
            kind: AttachmentKind::Image,
            size: 1,
            origin: None,
        }
    }

    fn session(blocks: Vec<Block>) -> Session {
        Session {
            busy: true,
            ..test_session(codex::ID, "/repo", blocks)
        }
    }

    fn tool(decided: Option<ApprovalDecision>) -> Block {
        Block::Tool(ToolBlock {
            id: "t".into(),
            call_id: Some("c".into()),
            title: "npm test".into(),
            kind: Some("execute".into()),
            status: Some("pending".into()),
            detail: None,
            preview: None,
            background: false,
            streaming: true,
            approval: Some(ToolApproval {
                request_id: RequestId("7".into()),
                decided,
            }),
            agent_run: None,
        })
    }

    #[test]
    fn titles_a_session_from_the_prompts_first_line() {
        assert_eq!(
            title_from_prompt("  Fix the build\nthen test", claude::ID, &[]),
            "claude · Fix the build"
        );
        let long = "a".repeat(80);
        let title = title_from_prompt(&long, pi::ID, &[]);
        assert_eq!(title, format!("pi · {}…", "a".repeat(71)));
        assert_eq!(
            title_from_prompt(
                "  ",
                codex::ID,
                &[
                    attachment("a.png"),
                    attachment(""),
                    attachment("b.png"),
                    attachment("c.png"),
                    attachment("d.png"),
                ]
            ),
            "codex · a.png, b.png, c.png"
        );
        assert_eq!(title_from_prompt("", opencode::ID, &[]), "opencode");
        assert_eq!(format_session_title(claude::ID, "  "), "claude");
    }

    #[test]
    fn the_fluent_info_icon_pasted_with_a_meeting_recap_stays_out_of_the_prompt_title() {
        assert_eq!(
            title_from_prompt(
                "transcript meet with Rowan \"\u{e946}\nAI-generated content may be incorrect",
                claude::ID,
                &[]
            ),
            "claude · transcript meet with Rowan \""
        );
        assert_eq!(
            title_from_prompt(" \u{e946} Recap \u{e946} notes \u{e946}\nrest", pi::ID, &[]),
            "pi · Recap  notes"
        );
        assert_eq!(
            title_from_prompt(" \u{e946} \nrest", codex::ID, &[attachment("a.png")]),
            "codex · a.png"
        );
        let full = format!("{}{}", "a".repeat(72), "\u{e946}");
        assert_eq!(
            title_from_prompt(&full, pi::ID, &[]),
            format!("pi · {}", "a".repeat(72))
        );
    }

    #[test]
    fn keeps_every_other_character_of_the_prompt_title() {
        let line =
            "Ship “Ünïcode” 🙂 👩‍💻 ❤️ 日本語 \"quoted\" 'single' `tick` \u{f8ff} \u{e700} \u{f0000}";
        assert_eq!(
            title_from_prompt(&format!("\n {line} \r\nnext"), claude::ID, &[]),
            format!("claude · {line}")
        );
        let spaced = format!("{} bb", "a".repeat(70));
        assert_eq!(
            title_from_prompt(&spaced, pi::ID, &[]),
            format!("pi · {} …", "a".repeat(70))
        );
        let trailing = format!("{}   \t", "a".repeat(72));
        assert_eq!(
            title_from_prompt(&trailing, pi::ID, &[]),
            format!("pi · {}", "a".repeat(72))
        );
    }

    #[test]
    fn keeps_a_manually_renamed_title() {
        let seed = title_from_prompt("Fix remote project titles", codex::ID, &[]);
        assert!(can_replace_session_title(&seed, codex::ID, "Codex", &seed));
        assert!(can_replace_session_title(
            "codex",
            codex::ID,
            "Codex",
            &seed
        ));
        assert!(can_replace_session_title(
            "Codex",
            codex::ID,
            "Codex",
            &seed
        ));
        assert!(!can_replace_session_title(
            "codex · My own title",
            codex::ID,
            "Codex",
            &seed
        ));
    }

    #[test]
    fn needs_input_while_a_request_or_question_waits() {
        assert!(session_needs_input(&session(vec![tool(None)])));
        assert!(!session_needs_input(&session(vec![tool(Some(
            ApprovalDecision::Allow
        ))])));
        assert!(session_needs_input(&session(vec![Block::Approval(
            ApprovalBlock {
                id: "a".into(),
                text: "Allow?".into(),
                request_id: RequestId("8".into()),
                decided: None,
            }
        )])));
        let quiet = session(vec![Block::System(SystemBlock {
            id: "s".into(),
            text: "Working".into(),
            notice: None,
            interjection: None,
            auth_required: false,
            start_timed_out: false,
            question_answer: None,
        })]);
        assert!(!session_needs_input(&quiet));
        let mut asked = quiet;
        asked.pending_question = Some(PendingQuestion {
            request_id: RequestId("3".into()),
            title: None,
            questions: Vec::new(),
            auto_resolve_at: None,
        });
        assert!(session_needs_input(&asked));
    }

    #[test]
    fn attention_names_what_waits() {
        assert_eq!(
            session_attention(&session(vec![tool(Some(ApprovalDecision::Allow))])),
            None
        );
        let waiting = session(vec![tool(Some(ApprovalDecision::Allow)), tool(None)]);
        assert_eq!(
            session_attention(&waiting),
            Some(SessionAttention {
                kind: SessionAttentionKind::Approval,
                title: "npm test".into(),
            })
        );
        let long = "x".repeat(MAX_ATTENTION_TITLE_CHARS + 1);
        let approval = session(vec![Block::Approval(ApprovalBlock {
            id: "a".into(),
            text: format!(" {long} "),
            request_id: RequestId("8".into()),
            decided: None,
        })]);
        let title = session_attention(&approval).unwrap().title;
        assert_eq!(title.chars().count(), MAX_ATTENTION_TITLE_CHARS);
        assert_eq!(
            title,
            format!("{}…", "x".repeat(MAX_ATTENTION_TITLE_CHARS - 1))
        );
        let exact = "y".repeat(MAX_ATTENTION_TITLE_CHARS);
        let approval = session(vec![Block::Approval(ApprovalBlock {
            id: "a".into(),
            text: exact.clone(),
            request_id: RequestId("8".into()),
            decided: None,
        })]);
        assert_eq!(session_attention(&approval).unwrap().title, exact);

        let question = |title: Option<&str>, header: Option<&str>| PendingQuestion {
            request_id: RequestId("3".into()),
            title: title.map(Into::into),
            questions: vec![UserQuestion {
                id: "q".into(),
                header: header.map(Into::into),
                prompt: "Which one?".into(),
                multi_select: false,
                allow_custom: true,
                options: Vec::new(),
            }],
            auto_resolve_at: None,
        };
        let asked = |pending: PendingQuestion| Session {
            pending_question: Some(pending),
            ..session(Vec::new())
        };
        let titles: Vec<_> = [
            question(Some("Pick a database"), Some("Database")),
            question(None, Some("Database")),
            question(Some(" "), None),
        ]
        .into_iter()
        .map(|pending| session_attention(&asked(pending)).unwrap())
        .collect();
        assert!(
            titles
                .iter()
                .all(|a| a.kind == SessionAttentionKind::Question)
        );
        let titles: Vec<_> = titles.into_iter().map(|a| a.title).collect();
        assert_eq!(titles, ["Pick a database", "Database", "Which one?"]);
    }
}
