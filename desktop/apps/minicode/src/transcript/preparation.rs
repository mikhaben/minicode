use super::*;

pub(crate) const EAGER_TAIL_DOCUMENTS: usize = 48;
const BACKGROUND_DOCUMENT_BATCH: usize = 128;

pub(crate) struct PreparedDocument {
    id: String,
    document: Document,
    resources: Option<resources::DocumentResources>,
}

pub(crate) fn prepare_document_batch(items: Vec<(String, ReplySource)>) -> Vec<PreparedDocument> {
    items
        .into_iter()
        .map(|(id, source)| {
            let document = Document::new(source.text());
            let resources = resources::document_resources(&document);
            PreparedDocument {
                id,
                document,
                resources,
            }
        })
        .collect()
}

struct Regrouped {
    turns: Turns,
    changes: TurnChanges,
    replaced: Vec<Turn>,
    only_text: bool,
}

struct DocumentEntry<'a> {
    id: String,
    text: &'a str,
    reply: Option<&'a Arc<Block>>,
}

fn document_entries<'a>(
    turns: &'a [Turn],
    expanded: &HashSet<String>,
    phase_open: &HashMap<String, bool>,
) -> Vec<DocumentEntry<'a>> {
    let opened = |id: &str| expanded.contains(id) || phase_open.get(id) == Some(&true);
    let mut entries = Vec::new();
    for turn in turns {
        let Turn::Agent(agent) = turn else {
            continue;
        };
        for block in &agent.blocks {
            match block.as_ref() {
                Block::Assistant(assistant) if !assistant.text.trim().is_empty() => {
                    entries.push(DocumentEntry {
                        id: assistant.id.clone(),
                        text: assistant.text.as_str(),
                        reply: Some(block),
                    });
                }
                Block::Reasoning(reasoning) if opened(&reasoning.id) => {
                    entries.push(DocumentEntry {
                        id: reasoning.id.clone(),
                        text: reasoning.text.as_str(),
                        reply: None,
                    });
                }
                Block::Tool(tool) if is_subagent_block(block) => {
                    if let Some(report) = subagent_report(block) {
                        entries.push(DocumentEntry {
                            id: report_key(&tool.id),
                            text: report,
                            reply: None,
                        });
                    }
                    let steps = tool.agent_run.iter().flat_map(|run| run.steps.iter());
                    for step in steps.filter(|step| step.kind != AgentStepKind::Tool) {
                        if opened(&step.id) {
                            entries.push(DocumentEntry {
                                id: step.id.clone(),
                                text: step.text.as_str(),
                                reply: None,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }
    entries
}

fn parse_eager_document(
    documents: &mut HashMap<String, Document>,
    on_demand: &mut HashMap<String, Document>,
    resources: &mut resources::Resources,
    id: &str,
    text: &str,
) {
    if let Some(cached) = on_demand.remove(id)
        && cached.text() == text
    {
        resources.sync_document(id, &cached);
        documents.insert(id.to_owned(), cached);
        return;
    }
    let document = documents.entry(id.to_owned()).or_default();
    if document.text() != text {
        document.set_text(text);
        resources.sync_document(id, document);
        #[cfg(test)]
        {
            gpui::frame_stats::count("documents parsed");
            gpui::frame_stats::add("markdown parse bytes", document.last_parse_bytes() as u32);
        }
    }
}

impl Transcript {
    pub(super) fn sync_opened_documents(&mut self) {
        let Some(turns) = &self.turns else {
            return;
        };
        let entries = document_entries(turns.list(), &self.expanded, &self.phase_open);
        let ids: HashSet<&str> = entries.iter().map(|entry| entry.id.as_str()).collect();
        let on_demand = self.on_demand_documents.get_mut();
        self.documents.retain(|id, _| ids.contains(id.as_str()));
        self.pending_documents
            .retain(|id, _| ids.contains(id.as_str()));
        on_demand.retain(|id, _| ids.contains(id.as_str()));
        self.resources
            .documents
            .retain(|id, _| ids.contains(id.as_str()));
        for entry in entries {
            if self
                .pending_documents
                .get(&entry.id)
                .is_some_and(|pending| pending.text() == entry.text)
            {
                continue;
            }
            self.pending_documents.remove(&entry.id);
            parse_eager_document(
                &mut self.documents,
                on_demand,
                &mut self.resources,
                &entry.id,
                entry.text,
            );
        }
        self.pending_queue
            .retain(|id| self.pending_documents.contains_key(id));
    }
}

fn block_ids(turn: &Turn) -> impl Iterator<Item = &str> {
    let (user, blocks) = match turn {
        Turn::User(user) => (Some(user.block.id.as_str()), &[][..]),
        Turn::Agent(agent) => (None, agent.blocks.as_slice()),
    };
    user.into_iter()
        .chain(blocks.iter().map(|block| block.id()))
}

impl Transcript {
    pub fn sync(&mut self, host: &HostSession) {
        self.sync_appearance(host, None, false, None);
    }

    pub(crate) fn expect_first_prompt_appearance(&mut self) {
        self.appearance.expect_prompt = true;
    }

    pub(crate) fn can_grow(&self, texts: &[Arc<Block>], session: &Session) -> bool {
        self.turns
            .as_ref()
            .is_some_and(|turns| turns.can_grow(texts, session))
    }

    fn regroup(&mut self, host: &HostSession, grown: Option<&[Arc<Block>]>) -> Regrouped {
        let mut previous = self.turns.take();
        if let Some(texts) = grown
            && let Some(turns) = previous.take()
        {
            match turns.grow(texts, &host.session) {
                Ok(Grown {
                    turns,
                    changes,
                    replaced,
                }) => {
                    #[cfg(test)]
                    gpui::frame_stats::add("transcript input blocks", texts.len() as u32);
                    return Regrouped {
                        turns,
                        changes,
                        replaced,
                        only_text: true,
                    };
                }
                Err(turns) => previous = Some(*turns),
            }
        }
        #[cfg(test)]
        gpui::frame_stats::add("transcript input blocks", host.session.blocks.len() as u32);
        let turns = group_turns(&host.session.blocks, &host.session, previous.as_ref())
            .with_sent_prompts(&self.sent_prompts, &self.promoted_drafts);
        let changes = turns.changes_since(previous.as_ref());
        let replaced = previous
            .as_ref()
            .map_or_else(Vec::new, |turns| turns.list()[changes.old.clone()].to_vec());
        Regrouped {
            turns,
            changes,
            replaced,
            only_text: false,
        }
    }

    pub(super) fn sync_appearance(
        &mut self,
        host: &HostSession,
        observed_at: Option<Instant>,
        animate_arrivals: bool,
        grown: Option<&[Arc<Block>]>,
    ) {
        #[cfg(all(test, target_os = "macos"))]
        let mut timings = PreparationTimings::default();
        let now = observed_at.filter(|_| animate_arrivals && self.turns.is_some());
        let Regrouped {
            turns,
            changes,
            replaced,
            only_text,
        } = self.regroup(host, grown);
        let old = replaced.as_slice();
        let new = &turns.list()[changes.new.clone()];
        let stream_at = now.filter(|_| self.session_busy || host.session.busy);
        self.session_busy = host.session.busy;
        self.appearance
            .bubbles(now, host, new, &self.block_rows, &self.agent_deliveries);
        self.appearance.first_prompt(observed_at, turns.list());
        #[cfg(all(test, target_os = "macos"))]
        timings.record("transcript grouping us");
        let mut removed = HashMap::new();
        for turn in old {
            if let Turn::Agent(agent) = turn {
                if let Some(drawn) = self.drawn.remove(&agent.id) {
                    removed.insert(agent.id.as_str(), drawn);
                }
                self.running_turns.remove(&agent.id);
            }
        }
        for turn in new {
            if let Turn::Agent(agent) = turn {
                let signature = identity(turn);
                let drawn = removed
                    .remove(agent.id.as_str())
                    .filter(|drawn| drawn.signature == signature)
                    .unwrap_or_else(|| Rc::new(Drawn::of(agent, signature)));
                self.drawn.insert(agent.id.clone(), drawn);
                if agent.state == TurnViewState::Running {
                    self.running_turns.insert(agent.id.clone());
                }
            }
        }
        self.appearance
            .items(now, old, new, &self.drawn, &self.block_rows);
        #[cfg(all(test, target_os = "macos"))]
        timings.record("transcript drawn us");
        self.cwd = Some(crate::session_review::work_cwd(host).to_owned());
        self.limited = host.session.usage_limit.is_some();
        self.limited_harness = Some(host.session.harness);
        self.session_id.clone_from(&host.session.id);
        self.agent_deliveries.sync(&host.session);
        self.editable = editable_turn(&host.session);
        if self.native_agents != host.session.native_agents {
            self.native_agents = host.session.native_agents.clone();
        }
        if self.running_turns.is_empty() {
            self.live.get_mut().clear();
            *self.arrivals.get_mut() = Arrivals::default();
        }
        self.resources.sync_turns(old, new, &changes);
        #[cfg(all(test, target_os = "macos"))]
        timings.record("transcript metadata us");
        let entries = document_entries(new, &self.expanded, &self.phase_open);
        let new_ids: HashSet<&str> = entries.iter().map(|entry| entry.id.as_str()).collect();
        for old_entry in document_entries(old, &self.expanded, &self.phase_open) {
            if !new_ids.contains(old_entry.id.as_str()) {
                self.documents.remove(&old_entry.id);
                self.pending_documents.remove(&old_entry.id);
                self.on_demand_documents.get_mut().remove(&old_entry.id);
                self.resources.documents.remove(&old_entry.id);
            }
        }
        #[cfg(test)]
        gpui::frame_stats::add("document turns visited", new.len() as u32);
        let reveal = self.reveal.as_deref();
        let prepending_older = changes.old.start == 0
            && changes.new.len() > changes.old.len()
            && changes.new.end < turns.list().len();
        let mut eager_remaining = if prepending_older {
            0
        } else {
            EAGER_TAIL_DOCUMENTS
        };
        let mut deferred_ids = Vec::new();
        let on_demand = self.on_demand_documents.get_mut();
        for entry in entries.into_iter().rev() {
            let stream_at = stream_at.filter(|_| entry.reply.is_some());
            let waiting = self
                .pending_documents
                .get(&entry.id)
                .is_some_and(|source| source.text() == entry.text);
            if self.parked.active && waiting {
                continue;
            }
            if let Some(document) = self.documents.get_mut(&entry.id) {
                self.pending_documents.remove(&entry.id);
                on_demand.remove(&entry.id);
                if document.text() != entry.text {
                    self.appearance
                        .update_document(&entry.id, document, entry.text, stream_at);
                    self.resources.sync_document(&entry.id, document);
                    #[cfg(test)]
                    {
                        gpui::frame_stats::count("documents parsed");
                        gpui::frame_stats::add(
                            "markdown parse bytes",
                            document.last_parse_bytes() as u32,
                        );
                    }
                }
                continue;
            }
            let deferred = entry
                .reply
                .filter(|_| reveal != Some(entry.id.as_str()) && eager_remaining == 0);
            let Some(source) = deferred else {
                if entry.reply.is_some() {
                    eager_remaining = eager_remaining.saturating_sub(1);
                }
                let was_deferred = self.pending_documents.remove(&entry.id).is_some();
                if stream_at.is_some() && !was_deferred {
                    let document = self.documents.entry(entry.id.clone()).or_default();
                    self.appearance
                        .update_document(&entry.id, document, entry.text, stream_at);
                    self.resources.sync_document(&entry.id, document);
                    #[cfg(test)]
                    {
                        gpui::frame_stats::count("documents parsed");
                        gpui::frame_stats::add(
                            "markdown parse bytes",
                            document.last_parse_bytes() as u32,
                        );
                    }
                } else {
                    parse_eager_document(
                        &mut self.documents,
                        on_demand,
                        &mut self.resources,
                        &entry.id,
                        entry.text,
                    );
                }
                continue;
            };
            if !waiting {
                self.pending_documents
                    .insert(entry.id.clone(), ReplySource::of(source));
                on_demand.remove(&entry.id);
            }
            deferred_ids.push(entry.id);
        }
        if self.parked.active {
            self.park_documents(new);
        }
        if deferred_ids.is_empty() {
            self.pending_queue
                .retain(|id| self.pending_documents.contains_key(id));
        } else {
            let promoted: HashSet<String> = deferred_ids.iter().cloned().collect();
            self.pending_queue
                .retain(|id| self.pending_documents.contains_key(id) && !promoted.contains(id));
            deferred_ids.append(&mut self.pending_queue);
            self.pending_queue = deferred_ids;
        }
        #[cfg(all(test, target_os = "macos"))]
        timings.record("transcript documents us");
        let mut rows = new
            .iter()
            .flat_map(|turn| self.turn_rows(turn))
            .collect::<Vec<_>>();
        if turns.list().is_empty() && has_pending_agent_messages(&host.session) {
            rows.push(Row {
                key: "pending-agent-messages".into(),
                signature: host.revision,
            });
        }
        let old_rows = if self.row_parts.is_empty() {
            0..self.feed.rows().len()
        } else {
            self.row_start(changes.old.start)..self.row_start(changes.old.end)
        };
        let shifted = old_rows.len() != rows.len();
        let same_parts = only_text
            && changes.old == changes.new
            && self.feed.rows()[old_rows.clone()]
                .iter()
                .map(|row| &row.key)
                .eq(rows.iter().map(|row| &row.key));
        let prepended_rows = (old_rows.start == 0
            && rows.len() > old_rows.len()
            && old_rows.end < self.feed.rows().len()
            && !self.feed.is_following())
        .then(|| {
            let top = self.feed.state().logical_scroll_top();
            (top.item_ix < old_rows.end || (top.item_ix == 0 && top.offset_in_item == gpui::px(0.)))
                .then_some((top, rows.len() - old_rows.len()))
        })
        .flatten();
        self.feed.splice(old_rows, rows);
        if let Some((top, added_rows)) = prepended_rows {
            self.feed.state().scroll_to(gpui::ListOffset {
                item_ix: top.item_ix + added_rows,
                offset_in_item: top.offset_in_item,
            });
        }
        for id in old.iter().flat_map(block_ids) {
            self.block_rows.remove(id);
        }
        if !same_parts {
            self.index_rows(turns.list());
        }
        #[cfg(all(test, target_os = "macos"))]
        timings.record("transcript rows us");
        let end = if shifted {
            turns.list().len()
        } else {
            changes.new.end
        };
        self.index_blocks(turns.list(), changes.new.start..end);
        #[cfg(all(test, target_os = "macos"))]
        timings.record("transcript block index us");
        self.turns = Some(turns);
        if let Some(block_id) = self.reveal.take() {
            self.reveal_block(&block_id);
        }
    }

    pub(crate) fn has_pending_documents(&self) -> bool {
        !self.pending_queue.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn pending_document_count(&self) -> usize {
        self.pending_documents.len()
    }

    pub(crate) fn next_pending_document_batch(&self) -> Vec<(String, ReplySource)> {
        self.pending_queue
            .iter()
            .filter_map(|id| {
                self.pending_documents
                    .get(id)
                    .map(|source| (id.clone(), source.clone()))
            })
            .take(BACKGROUND_DOCUMENT_BATCH)
            .collect()
    }

    pub(crate) fn install_prepared_documents(&mut self, prepared: Vec<PreparedDocument>) -> bool {
        let mut discovered = false;
        let mut prepared_ids = HashSet::new();
        let on_demand = self.on_demand_documents.get_mut();
        for item in prepared {
            if self
                .pending_documents
                .get(&item.id)
                .is_some_and(|source| source.text() == item.document.text())
            {
                prepared_ids.insert(item.id.clone());
                if self.resources.apply_document(&item.id, item.resources) {
                    discovered = true;
                }
                if self.parked.active {
                    continue;
                }
                self.pending_documents.remove(&item.id);
                on_demand.remove(&item.id);
                self.documents.insert(item.id, item.document);
            }
        }
        self.pending_queue
            .retain(|id| self.pending_documents.contains_key(id) && !prepared_ids.contains(id));
        discovered
    }
}
