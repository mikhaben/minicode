use minicode_display::session_title::session_display_title;
use minicode_protocol::sessions::{Block, RequestId, Session};

const BODY_MAX: usize = 240;

#[derive(Debug, Clone, Copy)]
pub(crate) enum SessionEvent<'a> {
    Finished,
    Approval(&'a RequestId),
    Question(&'a RequestId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SessionText {
    pub title: String,
    pub body: String,
}

pub(crate) fn session_text(
    session: &Session,
    product: &str,
    event: SessionEvent<'_>,
) -> SessionText {
    let title = session_display_title(&session.title, session.harness, product).to_owned();
    let harness = product;
    let body = match event {
        SessionEvent::Question(request_id) => {
            let question = session
                .pending_question
                .as_ref()
                .filter(|question| &question.request_id == request_id);
            let prompt = question.and_then(|question| {
                question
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
            });
            clip(&prompt.unwrap_or_else(|| format!("{harness} has a question for you")))
        }
        SessionEvent::Approval(request_id) => {
            let what = session.blocks.iter().find_map(|block| match &**block {
                Block::Tool(tool) => tool
                    .approval
                    .as_ref()
                    .filter(|approval| {
                        &approval.request_id == request_id && approval.decided.is_none()
                    })
                    .map(|_| tool.title.clone()),
                Block::Approval(approval)
                    if &approval.request_id == request_id && approval.decided.is_none() =>
                {
                    Some(approval.text.clone())
                }
                _ => None,
            });
            clip(&match what.filter(|what| !what.is_empty()) {
                Some(what) => format!("Approve: {what}"),
                None => format!("{harness} needs your approval"),
            })
        }
        SessionEvent::Finished => {
            let reply = session
                .blocks
                .iter()
                .rev()
                .find_map(|block| match &**block {
                    Block::Assistant(assistant) if !assistant.text.trim().is_empty() => {
                        Some(assistant.text.clone())
                    }
                    _ => None,
                });
            clip(&reply.unwrap_or_else(|| format!("{harness} finished")))
        }
    };
    SessionText { title, body }
}

pub(crate) fn clip(text: &str) -> String {
    let paragraph = paragraphs(text)
        .map(|part| part.split_whitespace().collect::<Vec<_>>().join(" "))
        .find(|part| !part.is_empty())
        .unwrap_or_default();
    if paragraph.chars().count() > BODY_MAX {
        let mut cut: String = paragraph.chars().take(BODY_MAX - 1).collect();
        cut.push('…');
        cut
    } else {
        paragraph
    }
}

fn paragraphs(text: &str) -> impl Iterator<Item = String> + '_ {
    let mut parts = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    let lines: Vec<&str> = text.split('\n').collect();
    for (index, line) in lines.iter().enumerate() {
        let inner = index > 0 && index + 1 < lines.len();
        if inner && line.trim().is_empty() {
            parts.push(current.join("\n"));
            current.clear();
        } else {
            current.push(line);
        }
    }
    parts.push(current.join("\n"));
    parts.into_iter()
}
