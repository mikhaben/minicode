use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use minicode_display::paths::display_path;
use minicode_display::tool_title::{ToolTitle, compose_tool_title, is_weak_tool_title};
use minicode_harness::api::harness_event::{GeneratedImage, HarnessEvent};
use minicode_harness::api::stream_text::snapshot_remainder;
use minicode_harness::api::tool_preview::{is_file_tool, merge_tool_preview, stub_file_preview};
use minicode_protocol::sessions::{
    AgentRun, AgentStep, AgentStepKind, ApprovalBlock, ApprovalDecision, AssistantBlock, Block,
    ImageBlock, ImageRef, NoticeKind, PendingQuestion, PreviewLineKind, QuestionAnswer,
    ReasoningBlock, RequestId, Session, SystemBlock, TaskItem, TaskStatus, TasksBlock,
    ToolApproval, ToolBlock, ToolPreview, TurnMetrics, UsageLimit, UserBlock,
};
use unicode_general_category::{GeneralCategory, get_general_category};

use super::context_usage::merge_context_usage;
use super::task_list::task_list_text;
use super::turns::last_turn_block;

mod agent_prompt;
mod tools;

use self::tools::{StepPatch, TasksPatch, ToolPatch, tool_finished, tool_open};

const MAX_TOOL_DETAIL_CHARS: usize = 8_000;
const MAX_AGENT_STEPS: usize = 300;
const MAX_AGENT_STEP_CHARS: usize = 2_000;
const MAX_COMPACT_LABEL_CHARS: usize = 240;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangedBlocks {
    pub ids: Vec<String>,
    pub fields: bool,
}

impl ChangedBlocks {
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty() && !self.fields
    }

    pub fn merge(&mut self, later: ChangedBlocks) {
        for id in later.ids {
            if !self.ids.contains(&id) {
                self.ids.push(id);
            }
        }
        self.fields |= later.fields;
    }

    fn note(&mut self, id: &str) {
        if !self.ids.iter().any(|changed| changed == id) {
            self.ids.push(id.to_owned());
        }
    }
}

pub fn apply_harness_event(session: &mut Session, event: &HarnessEvent) -> ChangedBlocks {
    let mut edit = Edit::new(session);
    match event {
        HarnessEvent::ObjectivesDelivered { .. } => {}
        HarnessEvent::MessageDelta { text } => edit.stream(Prose::Assistant, text),
        HarnessEvent::MessageSnapshot { text } => edit.snapshot(Prose::Assistant, text),
        HarnessEvent::MessageCompleted => edit.finish(Prose::Assistant),
        HarnessEvent::ReasoningDelta { text } => edit.stream(Prose::Reasoning, text),
        HarnessEvent::ReasoningSnapshot { text } => edit.snapshot(Prose::Reasoning, text),
        HarnessEvent::ReasoningCompleted => edit.finish(Prose::Reasoning),
        HarnessEvent::ImageGenerated {
            name, alt, image, ..
        } => edit.append_image(name, alt.as_deref(), image),
        HarnessEvent::ToolStarted {
            call_id,
            title,
            kind,
            status,
            background,
            preview,
            agent_model,
            ..
        } => edit.upsert_tool(ToolPatch {
            call_id,
            title: Some(title),
            kind: kind.as_deref(),
            status: status.as_deref(),
            detail: None,
            preview: preview.as_ref(),
            streaming: true,
            agent_model: agent_model.as_deref(),
            background: *background,
        }),
        HarnessEvent::ToolUpdated {
            call_id,
            title,
            kind,
            status,
            detail,
            preview,
            agent_model,
            ..
        } => edit.upsert_tool(ToolPatch {
            call_id,
            title: title.as_deref(),
            kind: kind.as_deref(),
            status: status.as_deref(),
            detail: detail.as_deref(),
            preview: preview.as_ref(),
            streaming: !matches!(
                status.as_deref(),
                Some("completed" | "failed" | "cancelled" | "canceled" | "paused" | "stopped")
            ),
            agent_model: agent_model.as_deref(),
            background: false,
        }),
        HarnessEvent::AgentStep {
            call_id,
            step_id,
            kind,
            text,
            tool_kind,
            status,
            detail,
            preview,
            agent_name,
            agent_type,
        } => edit.record_agent_step(StepPatch {
            call_id,
            step_id,
            kind: *kind,
            text,
            tool_kind: tool_kind.as_deref(),
            status: status.as_deref(),
            detail: detail.as_deref(),
            preview: preview.as_ref(),
            agent_name: agent_name.as_deref(),
            agent_type: agent_type.as_deref(),
        }),
        HarnessEvent::AgentPrompt { call_id, prompt } => edit.record_agent_prompt(call_id, prompt),
        HarnessEvent::ApprovalRequested {
            request_id,
            title,
            kind,
            call_id,
            preview,
        } => edit.attach_approval(
            request_id,
            title,
            kind.as_deref(),
            call_id.as_deref(),
            preview.as_ref(),
        ),
        HarnessEvent::ApprovalResolved {
            request_id,
            decision,
        } => edit.resolve_approval(request_id, *decision),
        HarnessEvent::QuestionAsked {
            request_id,
            title,
            questions,
            auto_resolve_at,
            ..
        } => {
            let question = PendingQuestion {
                request_id: request_id.clone(),
                title: non_empty(title.as_deref()),
                questions: questions.clone(),
                auto_resolve_at: *auto_resolve_at,
            };
            edit.changed.fields |= set(&mut edit.session.pending_question, Some(question));
        }
        HarnessEvent::QuestionUpdated {
            request_id,
            auto_resolve_at,
        } => {
            if let Some(question) = edit
                .session
                .pending_question
                .as_mut()
                .filter(|question| question.request_id == *request_id)
            {
                edit.changed.fields |= set(&mut question.auto_resolve_at, *auto_resolve_at);
            }
        }
        HarnessEvent::QuestionResolved { request_id, .. } => {
            let session = &mut *edit.session;
            if session
                .pending_question
                .as_ref()
                .is_some_and(|question| question.request_id == *request_id)
            {
                session.pending_question = None;
                edit.changed.fields = true;
            }
        }
        HarnessEvent::Context { used, window } => {
            let next = merge_context_usage(edit.session.context.as_ref(), *used, *window);
            edit.changed.fields |= set(&mut edit.session.context, Some(next));
        }
        HarnessEvent::ContextUnknown => {
            edit.changed.fields |= set(&mut edit.session.context, None);
        }
        HarnessEvent::TurnMetrics(metrics) => edit.merge_turn_metrics(metrics),
        HarnessEvent::TasksUpdated {
            key,
            explanation,
            merge,
            authoritative,
            provider_session_id,
            items,
        } => edit.upsert_task_list(TasksPatch {
            key: key.as_deref(),
            explanation: explanation.as_deref(),
            merge: *merge,
            authoritative: *authoritative,
            provider_session_id: provider_session_id.as_deref(),
            items,
        }),
        HarnessEvent::BackgroundUpdated { tasks, agents } => {
            let agents = u32::try_from((*agents).min(tasks.len())).unwrap_or(u32::MAX);
            edit.changed.fields |= set(&mut edit.session.background_tasks, tasks.clone());
            edit.changed.fields |= set(&mut edit.session.background_agents, agents);
        }
        HarnessEvent::RetryUpdated { text } => {
            let text = non_empty(text.as_deref());
            edit.changed.fields |= set(&mut edit.session.provider_retry, text);
        }
        HarnessEvent::Error {
            message,
            continues,
            auth_required,
            ..
        } => {
            if !continues {
                edit.fail_streaming();
            }
            let repeated = !continues && !auth_required && turn_said(edit.session, message);
            if !repeated {
                edit.append(error_line(message.clone(), *auth_required));
            }
        }
        HarnessEvent::TurnStarted { provider_turn_id } => edit.turn_started(provider_turn_id),
        HarnessEvent::ConfigChanged {
            model,
            model_settings,
        } => {
            if let Some(model) = non_empty(model.as_deref()) {
                edit.changed.fields |= set(&mut edit.session.model, model);
            }
            if !model_settings.is_empty() {
                let mut merged = edit.session.model_settings.clone();
                merged.extend(model_settings.clone());
                edit.changed.fields |= set(&mut edit.session.model_settings, merged);
            }
        }
        HarnessEvent::Status { text } => edit.append_status(text),
        HarnessEvent::UsageLimited { resets_at, .. } => {
            let limit = UsageLimit {
                resets_at: *resets_at,
                resume_at_reset: false,
                rotation_error: None,
                account_block: None,
            };
            edit.changed.fields |= set(&mut edit.session.usage_limit, Some(limit));
        }
        HarnessEvent::AccountBlocked { reason } => {
            let limit = UsageLimit {
                account_block: Some(*reason),
                ..UsageLimit::default()
            };
            edit.changed.fields |= set(&mut edit.session.usage_limit, Some(limit));
        }
    }
    edit.changed
}

pub fn stop_streaming(session: &mut Session, ended_at: i64) -> ChangedBlocks {
    let mut edit = Edit::new(session);
    edit.stop(Some(ended_at));
    edit.changed
}

pub fn append_block(session: &mut Session, block: Block) -> ChangedBlocks {
    let mut edit = Edit::new(session);
    edit.append(block);
    edit.changed
}

pub fn end_open_tools(
    session: &mut Session,
    from: usize,
    status: &str,
    background: bool,
) -> ChangedBlocks {
    let mut edit = Edit::new(session);
    for index in from..edit.blocks().len() {
        let open = matches!(
            &*edit.blocks()[index],
            Block::Tool(tool) if (background || !tool.background) && tool_open(tool)
        );
        if open && let Block::Tool(tool) = edit.edit(index) {
            tool.streaming = false;
            tool.status = Some(status.to_owned());
        }
    }
    edit.changed
}

pub fn turn_said(session: &Session, message: &str) -> bool {
    let from = last_turn_block(&session.blocks).unwrap_or(0);
    let message = message.trim();
    !message.is_empty()
        && session.blocks[from..]
            .iter()
            .rev()
            .find_map(|block| match &**block {
                Block::Assistant(reply) => Some(reply.text.trim() == message),
                _ => None,
            })
            .unwrap_or(false)
}

struct Edit<'a> {
    session: &'a mut Session,
    changed: ChangedBlocks,
}

impl<'a> Edit<'a> {
    fn new(session: &'a mut Session) -> Self {
        Edit {
            session,
            changed: ChangedBlocks::default(),
        }
    }

    fn blocks(&self) -> &[Arc<Block>] {
        &self.session.blocks
    }

    fn edit(&mut self, index: usize) -> &mut Block {
        let block = Arc::make_mut(&mut self.session.blocks[index]);
        self.changed.note(block.id());
        block
    }

    fn replace(&mut self, index: usize, block: Block) {
        self.changed.note(block.id());
        self.session.blocks[index] = Arc::new(block);
    }

    fn push(&mut self, block: Block) {
        self.changed.note(block.id());
        self.session.blocks.push(Arc::new(block));
    }

    fn remove(&mut self, index: usize) {
        self.session.blocks.remove(index);
        self.changed.fields = true;
    }

    fn append(&mut self, block: Block) {
        if !is_transparent_to_prose(&block) {
            self.seal_last_stream();
        }
        self.push(block);
    }

    fn seal_last_stream(&mut self) {
        if let Some(index) = last_prose_anchor(self.blocks())
            && matches!(
                &*self.blocks()[index],
                Block::Assistant(AssistantBlock {
                    streaming: true,
                    ..
                }) | Block::Reasoning(ReasoningBlock {
                    streaming: true,
                    ..
                })
            )
        {
            close_stream(self.edit(index));
            self.drop_wordless_replies();
        }
    }

    fn drop_wordless_replies(&mut self) {
        let mut dropped = Vec::new();
        self.session.blocks.retain(|block| match &**block {
            Block::Assistant(AssistantBlock {
                streaming: false,
                text,
                id,
            }) if !readable(text) => {
                dropped.push(id.clone());
                false
            }
            _ => true,
        });
        if !dropped.is_empty() {
            self.changed.ids.retain(|id| !dropped.contains(id));
            self.changed.fields = true;
        }
    }

    fn stream(&mut self, role: Prose, input: &str) {
        if role == Prose::Reasoning && input.is_empty() {
            return;
        }
        if let Some(index) = last_prose_anchor(self.blocks())
            && let Some((_, true)) = prose(&self.blocks()[index], role)
        {
            if !input.is_empty()
                && let Some(text) = prose_text_mut(self.edit(index))
            {
                text.push_str(input);
            }
            return;
        }
        self.seal_last_stream();
        let id = new_block_id();
        let text = input.to_owned();
        self.push(match role {
            Prose::Assistant => Block::Assistant(AssistantBlock {
                id,
                text,
                streaming: true,
            }),
            Prose::Reasoning => Block::Reasoning(ReasoningBlock {
                id,
                text,
                streaming: true,
            }),
        });
    }

    fn snapshot(&mut self, role: Prose, input: &str) {
        let already = last_prose_anchor(self.blocks())
            .and_then(|index| prose(&self.blocks()[index], role))
            .filter(|(_, streaming)| *streaming)
            .map_or("", |(text, _)| text);
        let extra = snapshot_remainder(already, input).to_owned();
        if !extra.is_empty() {
            self.stream(role, &extra);
        }
    }

    fn finish(&mut self, role: Prose) {
        for index in 0..self.blocks().len() {
            if matches!(prose(&self.blocks()[index], role), Some((_, true))) {
                close_stream(self.edit(index));
            }
        }
        self.drop_wordless_replies();
    }

    fn append_status(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let last = self
            .blocks()
            .iter()
            .map(|block| &**block)
            .rfind(|block| !matches!(block, Block::Reasoning(_)) && !is_question_answer(block));
        if let Some(Block::System(line)) = last
            && line.text == text
        {
            return;
        }
        self.append(system_line(text.to_owned(), None));
    }

    fn append_image(&mut self, name: &str, alt: Option<&str>, image: &GeneratedImage) {
        let GeneratedImage::Saved {
            blob_id,
            mime_type,
            size,
        } = image
        else {
            return;
        };
        self.append(Block::Image(ImageBlock {
            id: new_block_id(),
            image: ImageRef {
                blob_id: blob_id.clone(),
                name: name.to_owned(),
                mime_type: mime_type.clone(),
                size: *size,
                alt: non_empty(alt),
            },
        }));
    }

    fn turn_started(&mut self, provider_turn_id: &str) {
        let Some(index) = last_turn_block(self.blocks()) else {
            return;
        };
        if let Block::User(user) = &*self.blocks()[index]
            && user.provider_turn_id.as_deref() != Some(provider_turn_id)
            && let Block::User(user) = self.edit(index)
        {
            user.provider_turn_id = Some(provider_turn_id.to_owned());
        }
    }

    fn merge_turn_metrics(&mut self, metrics: &TurnMetrics) {
        let Some(index) = last_turn_block(self.blocks()) else {
            return;
        };
        let Block::User(user) = &*self.blocks()[index] else {
            return;
        };
        let current = user.turn_metrics.clone().unwrap_or_default();
        let next = TurnMetrics {
            input_tokens: metrics.input_tokens.or(current.input_tokens),
            output_tokens: metrics.output_tokens.or(current.output_tokens),
            cache_read_tokens: metrics.cache_read_tokens.or(current.cache_read_tokens),
            cache_write_tokens: metrics.cache_write_tokens.or(current.cache_write_tokens),
            cache_hit_percent: metrics.cache_hit_percent.or(current.cache_hit_percent),
        };
        if user.turn_metrics.as_ref() != Some(&next)
            && let Block::User(user) = self.edit(index)
        {
            user.turn_metrics = Some(next);
        }
    }

    fn stop(&mut self, ended_at: Option<i64>) {
        self.settle_pending_approvals();
        let session = &mut *self.session;
        let mut fields = set(&mut session.busy, false);
        fields |= set(&mut session.provider_retry, None);
        fields |= set(&mut session.pending_question, None);
        self.changed.fields |= fields;
        for index in 0..self.blocks().len() {
            if in_progress(&self.blocks()[index]) {
                stop_progress(self.edit(index));
            }
        }
        self.drop_wordless_replies();
        if let Some(ended_at) = ended_at {
            self.stamp_turn_duration(ended_at);
        }
    }

    fn settle_pending_approvals(&mut self) {
        let before = self.blocks().len();
        self.session.blocks.retain(|block| {
            !matches!(
                &**block,
                Block::Approval(ApprovalBlock { decided: None, .. })
            )
        });
        if self.blocks().len() != before {
            self.changed.fields = true;
        }
        for index in 0..self.blocks().len() {
            let waiting = matches!(
                &*self.blocks()[index],
                Block::Tool(ToolBlock {
                    approval: Some(ToolApproval { decided: None, .. }),
                    ..
                })
            );
            if waiting && let Block::Tool(tool) = self.edit(index) {
                tool.streaming = false;
                if !tool_finished(tool.status.as_deref()) {
                    tool.status = Some("cancelled".to_owned());
                }
                if let Some(approval) = &mut tool.approval {
                    approval.decided = Some(ApprovalDecision::Cancelled);
                }
            }
        }
    }

    fn fail_streaming(&mut self) {
        let open: HashSet<String> = self
            .blocks()
            .iter()
            .filter_map(|block| match &**block {
                Block::Tool(tool)
                    if tool.streaming
                        || matches!(
                            lowercase(tool.status.as_deref()).as_str(),
                            "in_progress" | "pending" | "running"
                        ) =>
                {
                    Some(tool.id.clone())
                }
                _ => None,
            })
            .collect();
        self.stop(None);
        for index in 0..self.blocks().len() {
            let failed = matches!(
                &*self.blocks()[index],
                Block::Tool(tool) if open.contains(&tool.id) && tool.status.as_deref() != Some("failed")
            );
            if failed && let Block::Tool(tool) = self.edit(index) {
                tool.streaming = false;
                tool.status = Some("failed".to_owned());
            }
        }
    }

    fn stamp_turn_duration(&mut self, ended_at: i64) {
        let Some(index) = last_turn_block(self.blocks()) else {
            return;
        };
        let Block::User(UserBlock {
            duration_ms: None,
            started_at: Some(started_at),
            ..
        }) = &*self.blocks()[index]
        else {
            return;
        };
        let duration = u64::try_from(ended_at.saturating_sub(*started_at)).unwrap_or(0);
        if let Block::User(user) = self.edit(index) {
            user.duration_ms = Some(duration);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Prose {
    Assistant,
    Reasoning,
}

fn prose(block: &Block, role: Prose) -> Option<(&str, bool)> {
    match (block, role) {
        (Block::Assistant(block), Prose::Assistant) => Some((&block.text, block.streaming)),
        (Block::Reasoning(block), Prose::Reasoning) => Some((&block.text, block.streaming)),
        _ => None,
    }
}

fn prose_text_mut(block: &mut Block) -> Option<&mut String> {
    match block {
        Block::Assistant(block) => Some(&mut block.text),
        Block::Reasoning(block) => Some(&mut block.text),
        _ => None,
    }
}

fn is_streaming(block: &Block) -> bool {
    match block {
        Block::Assistant(block) => block.streaming,
        Block::Reasoning(block) => block.streaming,
        Block::Tool(block) => block.streaming,
        _ => false,
    }
}

fn readable(text: &str) -> bool {
    text.chars().any(|c| {
        !c.is_whitespace()
            && !matches!(
                get_general_category(c),
                GeneralCategory::ConnectorPunctuation
                    | GeneralCategory::DashPunctuation
                    | GeneralCategory::OpenPunctuation
                    | GeneralCategory::ClosePunctuation
                    | GeneralCategory::InitialPunctuation
                    | GeneralCategory::FinalPunctuation
                    | GeneralCategory::OtherPunctuation
            )
    })
}

fn close_stream(block: &mut Block) {
    match block {
        Block::Assistant(block) => block.streaming = false,
        Block::Reasoning(block) => block.streaming = false,
        Block::Tool(block) => block.streaming = false,
        _ => {}
    }
}

fn in_progress(block: &Block) -> bool {
    is_streaming(block)
        || matches!(block, Block::Tasks(list) if list.items.iter().any(|item| item.status == TaskStatus::InProgress))
}

fn stop_progress(block: &mut Block) {
    close_stream(block);
    if let Block::Tasks(list) = block {
        let mut reset = false;
        for item in &mut list.items {
            if item.status == TaskStatus::InProgress {
                item.status = TaskStatus::Pending;
                reset = true;
            }
        }
        if reset {
            list.text = task_list_text(&list.items);
        }
    }
}

pub fn insert_question_answer(
    session: &mut Session,
    block_id: String,
    after_block_id: Option<&str>,
    answer: QuestionAnswer,
) -> ChangedBlocks {
    if session.blocks.iter().any(|block| block.id() == block_id) {
        return ChangedBlocks::default();
    }
    let mut at = match after_block_id {
        Some(id) => {
            let Some(index) = session.blocks.iter().position(|block| block.id() == id) else {
                return ChangedBlocks::default();
            };
            index + 1
        }
        None => {
            if !session.blocks.iter().all(|block| is_question_answer(block)) {
                return ChangedBlocks::default();
            }
            session.blocks.len()
        }
    };
    while at < session.blocks.len() && is_question_answer(&session.blocks[at]) {
        at += 1;
    }
    if session.blocks[at..].iter().any(
        |block| matches!(&**block, Block::System(line) if line.notice == Some(NoticeKind::Reset)),
    ) {
        return ChangedBlocks::default();
    }
    let block = Block::System(SystemBlock {
        id: block_id.clone(),
        text: "Answered question".to_owned(),
        notice: None,
        interjection: None,
        auth_required: false,
        start_timed_out: false,
        question_answer: Some(answer),
    });
    session.blocks.insert(at, Arc::new(block));
    ChangedBlocks {
        fields: true,
        ids: vec![block_id],
    }
}

fn is_question_answer(block: &Block) -> bool {
    matches!(block, Block::System(line) if line.question_answer.is_some())
}

fn is_transparent_to_prose(block: &Block) -> bool {
    matches!(
        block,
        Block::System(line) if line.interjection.is_none() || line.question_answer.is_some()
    )
}

fn last_prose_anchor(blocks: &[Arc<Block>]) -> Option<usize> {
    blocks
        .iter()
        .rposition(|block| !is_transparent_to_prose(block))
}

fn tool_call_id(block: &Block) -> Option<&str> {
    match block {
        Block::Tool(tool) => tool.call_id.as_deref(),
        _ => None,
    }
}

fn system_line(text: String, notice: Option<NoticeKind>) -> Block {
    Block::System(SystemBlock {
        id: new_block_id(),
        text,
        notice,
        interjection: None,
        auth_required: false,
        start_timed_out: false,
        question_answer: None,
    })
}

fn error_line(text: String, auth_required: bool) -> Block {
    Block::System(SystemBlock {
        id: new_block_id(),
        text,
        notice: Some(NoticeKind::Error),
        interjection: None,
        auth_required,
        start_timed_out: false,
        question_answer: None,
    })
}

fn new_block_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn set<T: PartialEq>(slot: &mut T, value: T) -> bool {
    if *slot == value {
        return false;
    }
    *slot = value;
    true
}

fn non_empty(value: Option<&str>) -> Option<String> {
    value.filter(|value| !value.is_empty()).map(str::to_owned)
}

fn lowercase(value: Option<&str>) -> String {
    value.unwrap_or("").to_lowercase()
}

#[cfg(test)]
mod tests;
