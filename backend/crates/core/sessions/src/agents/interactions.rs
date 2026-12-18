use minicode_protocol::sessions::{Block, RequestId, Session};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InteractionKind {
    Approval,
    Question,
}

impl InteractionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            InteractionKind::Approval => "approval",
            InteractionKind::Question => "question",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingInteraction {
    pub kind: InteractionKind,
    pub request_id: RequestId,
    pub label: String,
    pub detail: String,
}

pub fn pending_interaction(session: &Session) -> Option<PendingInteraction> {
    if let Some(question) = &session.pending_question {
        let label = question
            .title
            .clone()
            .filter(|title| !title.is_empty())
            .or_else(|| {
                question
                    .questions
                    .first()
                    .map(|first| first.prompt.clone())
                    .filter(|prompt| !prompt.is_empty())
            })
            .unwrap_or_else(|| "Question".to_owned());
        return Some(PendingInteraction {
            kind: InteractionKind::Question,
            request_id: question.request_id.clone(),
            label,
            detail: String::new(),
        });
    }
    session
        .blocks
        .iter()
        .rev()
        .find_map(|block| match &**block {
            Block::Tool(tool) => tool
                .approval
                .as_ref()
                .filter(|approval| approval.decided.is_none())
                .map(|approval| PendingInteraction {
                    kind: InteractionKind::Approval,
                    request_id: approval.request_id.clone(),
                    label: tool.title.clone(),
                    detail: tool.detail.clone().unwrap_or_default(),
                }),
            Block::Approval(approval) if approval.decided.is_none() => Some(PendingInteraction {
                kind: InteractionKind::Approval,
                request_id: approval.request_id.clone(),
                label: approval.text.clone(),
                detail: String::new(),
            }),
            _ => None,
        })
}
