use super::feed_rows::item_block_ids;
use super::incoming::{AgentDeliveries, agent_bubble_id, incoming_bubble_id, queued_bubble_id};
use super::*;
use minicode_app_client::rules::accounts::turn_usage_limit;
use minicode_markdown::{Block as MarkdownBlock, Inline, TopBlock};
use minicode_ui::appear::APPEAR;
use minicode_ui::markdown::{ChunkFocus, stream_text_parts};
use minicode_ui::motion;
use std::ops::Range;

#[derive(Default)]
pub(super) struct Appearances {
    arrived: HashMap<String, Instant>,
    pending_agents: HashSet<String>,
    chunks: HashMap<String, Rc<Vec<ChunkFocus>>>,
    pub(super) expect_prompt: bool,
}

impl Appearances {
    pub(super) fn first_prompt(&mut self, now: Option<Instant>, turns: &[Turn]) {
        if !self.expect_prompt {
            return;
        }
        let Some(prompt) = turns.iter().find_map(|turn| match turn {
            Turn::User(user) if !user.block.draft && user.block.agent_messages.is_empty() => {
                Some(user)
            }
            _ => None,
        }) else {
            return;
        };
        self.expect_prompt = false;
        if let Some(now) = now {
            self.arrived.entry(prompt.id.clone()).or_insert(now);
        }
    }

    pub(super) fn bubbles(
        &mut self,
        now: Option<Instant>,
        host: &HostSession,
        new: &[Turn],
        block_rows: &HashMap<String, usize>,
        deliveries: &AgentDeliveries,
    ) {
        let session = &host.session;
        let pending = if has_pending_agent_messages(session) {
            session
                .queued_messages
                .iter()
                .flat_map(|queue| {
                    queue
                        .agent_messages
                        .iter()
                        .enumerate()
                        .filter(|(_, message)| is_incoming_message(message))
                        .map(|(index, message)| queued_bubble_id(&queue.id, index, message))
                })
                .chain(
                    session
                        .pending_agent_messages
                        .iter()
                        .filter(|message| is_incoming_message(message))
                        .filter_map(|message| message.delivery_id.as_deref().map(agent_bubble_id)),
                )
                .collect::<HashSet<_>>()
        } else {
            HashSet::new()
        };
        if let Some(now) = now {
            for id in pending.difference(&self.pending_agents) {
                if id
                    .strip_prefix("agent-message:")
                    .is_none_or(|delivery| !deliveries.knows(delivery))
                {
                    self.arrived.insert(id.clone(), now);
                }
            }
            self.new_bubbles(now, new, block_rows, deliveries, &pending);
        }
        self.pending_agents = pending;
        self.arrived.retain(|_, started| {
            now.is_some_and(|now| now.saturating_duration_since(*started) < APPEAR)
        });
        self.chunks.retain(|_, chunks| {
            now.is_some_and(|now| chunks.last().is_some_and(|chunk| chunk.active(now)))
        });
    }

    fn new_bubbles(
        &mut self,
        now: Instant,
        new: &[Turn],
        block_rows: &HashMap<String, usize>,
        deliveries: &AgentDeliveries,
        pending: &HashSet<String>,
    ) {
        for turn in new {
            let Turn::User(user) = turn else { continue };
            if user.block.draft {
                continue;
            }
            let known_block = block_rows.contains_key(&user.block.id);
            let messages = &user.block.agent_messages;
            if !messages.iter().any(is_incoming_message) {
                if !known_block {
                    self.arrived.insert(user.id.clone(), now);
                }
            } else {
                for (index, message) in messages.iter().enumerate() {
                    if !is_incoming_message(message)
                        || (known_block && message.delivery_id.is_none())
                        || message
                            .delivery_id
                            .as_deref()
                            .is_some_and(|id| deliveries.knows(id))
                    {
                        continue;
                    }
                    let id = incoming_bubble_id(&user.id, index, messages.len(), message);
                    if !self.pending_agents.contains(&id) && !pending.contains(&id) {
                        self.arrived.entry(id).or_insert(now);
                    }
                }
            }
        }
    }

    pub(super) fn items(
        &mut self,
        now: Option<Instant>,
        old: &[Turn],
        new: &[Turn],
        drawn: &HashMap<String, Rc<Drawn>>,
        block_rows: &HashMap<String, usize>,
    ) {
        let Some(now) = now else { return };
        for turn in new {
            let Turn::Agent(agent) = turn else { continue };
            if agent.error.is_some()
                && !old.iter().any(|old| {
                    matches!(old, Turn::Agent(old) if old.id == agent.id && old.error.is_some())
                })
            {
                self.arrived.entry(failure_key(&agent.id)).or_insert(now);
            }
            if turn_usage_limit(agent).is_some()
                && !old.iter().any(|old| {
                    matches!(old, Turn::Agent(old) if old.id == agent.id && turn_usage_limit(old).is_some())
                })
            {
                self.arrived.entry(limit_key(&agent.id)).or_insert(now);
            }
            let Some(drawn) = drawn.get(&agent.id) else {
                continue;
            };
            for item in &drawn.items {
                let mut blocks = item_block_ids(item).peekable();
                let Some(key) = blocks.peek().copied() else {
                    continue;
                };
                if !blocks.any(|id| block_rows.contains_key(id)) {
                    self.arrived.entry(key.to_owned()).or_insert(now);
                }
            }
        }
    }

    pub(super) fn update_document(
        &mut self,
        id: &str,
        document: &mut Document,
        text: &str,
        now: Option<Instant>,
    ) {
        let old_len = document.text().len();
        let append = now.filter(|_| text.starts_with(document.text()));
        let draws_ink = append.is_some() && !text[old_len..].trim().is_empty();
        let old_tail = draws_ink
            .then(|| document.blocks().last().cloned())
            .flatten();
        document.set_text(text);
        let Some(now) = append else {
            self.chunks.remove(id);
            return;
        };
        if !draws_ink {
            return;
        }
        let blocks = document.blocks();
        let first = blocks.partition_point(|block| block.range.end <= old_len);
        let visible_end = old_tail.as_deref().map_or(0, |old| old.range.end);
        let chunks = self.chunks.entry(id.to_owned()).or_default();
        let chunks = Rc::make_mut(chunks);
        chunks.retain(|chunk| chunk.active(now));
        for block in &blocks[first..] {
            let start = block.range.start;
            let previous = old_tail.as_deref().filter(|old| old.range.start == start);
            let Some((bytes, whole)) = added_text(previous, block, visible_end) else {
                if previous.is_some() {
                    chunks.retain(|chunk| chunk.source_start != start);
                }
                continue;
            };
            if bytes.is_empty() {
                continue;
            }
            if let Some(last) = chunks.last_mut()
                && last.source_start == start
                && last.whole == whole
                && last.bytes.end == bytes.start
                && now.saturating_duration_since(last.started) < motion::TICK
            {
                last.bytes.end = bytes.end;
            } else {
                chunks.push(ChunkFocus {
                    source_start: start,
                    bytes,
                    whole,
                    started: now,
                });
            }
        }
        if chunks.is_empty() {
            self.chunks.remove(id);
        }
    }

    pub(super) fn reply(&self, id: &str, now: Instant) -> Option<Rc<Vec<ChunkFocus>>> {
        let chunks = self.chunks.get(id)?;
        chunks.last().filter(|chunk| chunk.active(now))?;
        Some(chunks.clone())
    }

    pub(super) fn arrived_at(&self, key: &str, paint: &Paint) -> Option<Instant> {
        self.arrived.get(key).copied().filter(|started| {
            paint.appear && !paint.history && paint.now.saturating_duration_since(*started) < APPEAR
        })
    }

    pub(super) fn appear(&self, key: &str, paint: &Paint, element: AnyElement) -> AnyElement {
        match self.arrived_at(key, paint) {
            Some(started) => minicode_ui::appear::appear(started, element).into_any_element(),
            None => element,
        }
    }
}

pub(super) fn failure_key(turn: &str) -> String {
    format!("{turn}#failure")
}

pub(super) fn limit_key(turn: &str) -> String {
    format!("{turn}#limit")
}

fn prose(block: &MarkdownBlock) -> Option<&[Inline]> {
    match block {
        MarkdownBlock::Paragraph(inlines) | MarkdownBlock::Heading { inlines, .. }
            if !inlines.iter().any(|inline| inline.image.is_some()) =>
        {
            Some(inlines)
        }
        _ => None,
    }
}

fn visible_prefix<'a>(
    old: impl Iterator<Item = &'a str>,
    new: impl Iterator<Item = &'a str>,
) -> Option<usize> {
    let mut new = new.map(str::as_bytes);
    let mut remaining = &[][..];
    let mut prefix = 0;
    for mut old in old.map(str::as_bytes) {
        while !old.is_empty() {
            if remaining.is_empty() {
                remaining = new.find(|part| !part.is_empty())?;
            }
            let len = old.len().min(remaining.len());
            if old[..len] != remaining[..len] {
                return None;
            }
            prefix += len;
            old = &old[len..];
            remaining = &remaining[len..];
        }
    }
    Some(prefix)
}

fn added_text(
    previous: Option<&TopBlock>,
    block: &TopBlock,
    previous_end: usize,
) -> Option<(Range<usize>, bool)> {
    let new_block = block.range.start >= previous_end;
    let old = previous.map(|block| &block.block);
    if let Some(new) = prose(&block.block) {
        let len = new.iter().map(|inline| inline.text.len()).sum();
        let from = if new_block {
            0
        } else {
            let old = old.and_then(prose)?;
            visible_prefix(
                old.iter().map(|inline| inline.text.as_str()),
                new.iter().map(|inline| inline.text.as_str()),
            )?
        };
        return Some((from..len, false));
    }
    if let MarkdownBlock::Code { code, .. } = &block.block {
        let from = if new_block {
            0
        } else {
            let MarkdownBlock::Code { code: old, .. } = old? else {
                return None;
            };
            if code.starts_with(old.as_str()) {
                old.len()
            } else {
                return None;
            }
        };
        return Some((from..code.len(), false));
    }
    let mut parts = Vec::new();
    stream_text_parts(&block.block, &mut parts);
    if parts.is_empty() {
        return new_block.then_some((0..1, true));
    }
    let len = parts.iter().map(|part| part.len()).sum();
    let from = if new_block {
        0
    } else {
        let mut previous = Vec::new();
        stream_text_parts(old?, &mut previous);
        visible_prefix(previous.into_iter(), parts.into_iter())?
    };
    Some((from..len, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn appearance_keeps_only_the_displayed_suffix_and_coalesces_subframe_chunks() {
        let mut motion = Appearances::default();
        let old = "Already **read** café";
        let mut document = Document::new(old);
        let first = Instant::now();
        let next = format!("{old} 🦀");
        motion.update_document("reply", &mut document, &next, Some(first));
        motion.update_document(
            "reply",
            &mut document,
            &format!("{next}!"),
            Some(first + Duration::from_millis(8)),
        );
        let chunks = motion.reply("reply", first).expect("new text");
        assert_eq!(chunks.len(), 1);
        assert_eq!(
            chunks[0].bytes,
            "Already read café".len().."Already read café 🦀!".len()
        );
        assert_eq!(chunks[0].started, first);
        assert!(
            motion
                .reply("reply", first + Duration::from_millis(235))
                .is_none()
        );
    }

    #[test]
    fn appearance_does_not_fade_a_reparsed_prefix_and_can_resume_after_it() {
        let mut motion = Appearances::default();
        let mut document = Document::new("One");
        let now = Instant::now();
        motion.update_document("reply", &mut document, "One **two", Some(now));
        assert!(motion.reply("reply", now).is_some());
        motion.update_document("reply", &mut document, "One **two**", Some(now));
        assert!(motion.reply("reply", now).is_none());
        motion.update_document("reply", &mut document, "One **two**!", Some(now));
        assert_eq!(motion.reply("reply", now).expect("suffix")[0].bytes, 7..8);
    }

    #[test]
    fn appearance_keeps_older_list_lines_and_code_at_full_ink() {
        let mut motion = Appearances::default();
        let mut document = Document::new("- first\n- second");
        let now = Instant::now();
        motion.update_document(
            "reply",
            &mut document,
            "- first\n- second\n- third",
            Some(now),
        );
        assert_eq!(
            motion.reply("reply", now).expect("list append")[0].bytes,
            11..16
        );
        let mut document = Document::new("```rust\nlet a = 1;\n");
        motion.update_document(
            "code",
            &mut document,
            "```rust\nlet a = 1;\nlet b = 2;\n",
            Some(now),
        );
        assert_eq!(
            motion.reply("code", now).expect("code append")[0].bytes,
            11..22
        );
    }

    #[test]
    fn appearance_accepts_text_after_previously_invisible_indentation() {
        let mut motion = Appearances::default();
        let mut document = Document::new("Prelude\n\n    ");
        let now = Instant::now();
        motion.update_document("reply", &mut document, "Prelude\n\n    echo", Some(now));
        assert_eq!(
            motion.reply("reply", now).expect("indented code")[0]
                .bytes
                .start,
            0
        );
    }
}
