use super::*;

#[derive(Clone, Debug, PartialEq)]
struct LastContext {
    busy: bool,
    pending_question: Option<PendingQuestion>,
    usage_limit: Option<UsageLimit>,
    background_tasks: Vec<String>,
    background_agents: u32,
    provider_retry: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
struct SegmentContext {
    harness: HarnessId,
    model: String,
    cwd: String,
    last: Option<LastContext>,
    from: usize,
    to: usize,
    continuation: bool,
    continues: bool,
}

#[derive(Clone, Debug)]
struct SegmentInputs {
    user: Option<Arc<Block>>,
    blocks: Vec<Arc<Block>>,
    context: SegmentContext,
}

#[derive(Clone, Debug, Default)]
pub struct Turns {
    pub(super) list: Arc<Vec<Turn>>,
    source: Vec<Arc<Block>>,
    context: Option<GroupingContext>,
    prepared: Vec<Arc<PreparedGroup>>,
    pub(super) has_sent_prompts: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct GroupingContext {
    harness: HarnessId,
    model: String,
    cwd: String,
}

#[derive(Clone, Debug)]
struct PreparedGroup {
    from: usize,
    turns: Vec<Turn>,
    inputs: HashMap<String, SegmentInputs>,
}

impl Turns {
    pub fn list(&self) -> &Arc<Vec<Turn>> {
        &self.list
    }

    pub fn changes_since(&self, previous: Option<&Turns>) -> TurnChanges {
        let old = previous.map_or(&[][..], |turns| turns.list.as_slice());
        changed_between(old, &self.list)
    }
}

fn changed_between(old: &[Turn], new: &[Turn]) -> TurnChanges {
    let prefix = old.iter().zip(new).take_while(|(a, b)| a.same(b)).count();
    let room = old.len().min(new.len()) - prefix;
    let suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(room)
        .take_while(|(a, b)| a.same(b))
        .count();
    TurnChanges {
        old: prefix..old.len() - suffix,
        new: prefix..new.len() - suffix,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnChanges {
    pub old: std::ops::Range<usize>,
    pub new: std::ops::Range<usize>,
}

fn same_blocks(a: &[Arc<Block>], b: &[Arc<Block>]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| Arc::ptr_eq(a, b))
}

fn same_user(a: Option<&Arc<Block>>, b: Option<&Arc<Block>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

struct Steer {
    block: UserMessage,
    at: usize,
}

#[derive(Default)]
struct Group {
    from: usize,
    user: Option<UserMessage>,
    steers: Vec<Steer>,
    blocks: Vec<Arc<Block>>,
}

impl Group {
    fn is_empty(&self) -> bool {
        self.user.is_none() && self.blocks.is_empty()
    }
}

fn is_steer(block: &UserBlock, group: &Group) -> bool {
    block.turn.is_none()
        && !block.draft
        && group.user.as_ref().is_some_and(|user| user.turn.is_some())
}

fn user_turn(block: &UserMessage, previous: &HashMap<&str, &Turn>) -> Arc<UserTurnView> {
    let id = format!("user:{}", block.id);
    if let Some(Turn::User(old)) = previous.get(id.as_str())
        && Arc::ptr_eq(old.block.block(), block.block())
    {
        return old.clone();
    }
    let envelope = agent_envelope(&block.agent_messages);
    Arc::new(UserTurnView {
        local: false,
        copy_text: envelope
            .as_ref()
            .map_or_else(|| block.text.clone(), |envelope| envelope.body.clone()),
        note_block_id: block.id.clone(),
        id,
        block: block.clone(),
        envelope,
    })
}

fn affected_group(prepared: &[Arc<PreparedGroup>], changed: usize) -> usize {
    let mut affected = prepared
        .partition_point(|group| group.from <= changed)
        .saturating_sub(1);
    if affected > 0 && prepared[affected].from == changed {
        affected -= 1;
    }
    affected
}

impl GroupingContext {
    fn of(session: &Session) -> Self {
        Self {
            harness: session.harness,
            model: session.model.clone(),
            cwd: session.cwd.clone(),
        }
    }
}

pub struct Grown {
    pub turns: Turns,
    pub changes: TurnChanges,
    pub replaced: Vec<Turn>,
}

impl Turns {
    pub fn grow(mut self, texts: &[Arc<Block>], session: &Session) -> Result<Grown, Box<Turns>> {
        let Some(places) = self.text_places(texts, session) else {
            return Err(Box::new(self));
        };
        let Some(changed) = places.iter().copied().min() else {
            return Err(Box::new(self));
        };
        for (place, text) in places.into_iter().zip(texts) {
            self.source[place] = text.clone();
        }
        let affected = affected_group(&self.prepared, changed);
        let known = self.prepared.split_off(affected);
        let start = known.first().map_or(0, |group| group.from);
        let regrouped = regroup(&self.source, start, session, &known);
        let next: Vec<Turn> = turns_of(&regrouped).cloned().collect();
        self.prepared.extend(regrouped);
        let list = Arc::make_mut(&mut self.list);
        let first = list.len() - turns_of(&known).count();
        let changes = changed_between(&list[first..], &next);
        let changes = TurnChanges {
            old: first + changes.old.start..first + changes.old.end,
            new: first + changes.new.start..first + changes.new.end,
        };
        let replacement = next[changes.new.start - first..changes.new.end - first].to_vec();
        let replaced = list.splice(changes.old.clone(), replacement).collect();
        Ok(Grown {
            turns: self,
            changes,
            replaced,
        })
    }

    pub fn can_grow(&self, texts: &[Arc<Block>], session: &Session) -> bool {
        self.text_places(texts, session)
            .is_some_and(|places| !places.is_empty())
    }

    fn text_places(&self, texts: &[Arc<Block>], session: &Session) -> Option<Vec<usize>> {
        if self.has_sent_prompts || self.context.as_ref() != Some(&GroupingContext::of(session)) {
            return None;
        }
        texts.iter().map(|text| self.text_place(text)).collect()
    }

    fn text_place(&self, text: &Block) -> Option<usize> {
        let place = self
            .source
            .iter()
            .rposition(|known| known.id() == text.id())?;
        matches!(
            (self.source[place].as_ref(), text),
            (Block::Assistant(_), Block::Assistant(_)) | (Block::Reasoning(_), Block::Reasoning(_))
        )
        .then_some(place)
    }
}

fn turns_of(groups: &[Arc<PreparedGroup>]) -> impl Iterator<Item = &Turn> {
    groups.iter().flat_map(|group| &group.turns)
}

pub fn group_turns(blocks: &[Arc<Block>], session: &Session, previous: Option<&Turns>) -> Turns {
    let context = GroupingContext::of(session);
    let kept = previous
        .filter(|previous| previous.context.as_ref() == Some(&context))
        .map_or(0, |previous| {
            let changed = previous
                .source
                .iter()
                .zip(blocks)
                .position(|(old, new)| !Arc::ptr_eq(old, new))
                .unwrap_or(previous.source.len().min(blocks.len()));
            affected_group(&previous.prepared, changed)
        });
    let start = previous
        .and_then(|previous| previous.prepared.get(kept))
        .filter(|_| kept > 0)
        .map_or(0, |group| group.from);
    let (mut prepared, known) = previous.map_or((Vec::new(), &[][..]), |previous| {
        let (kept, known) = previous.prepared.split_at(kept);
        (kept.to_vec(), known)
    });
    prepared.extend(regroup(blocks, start, session, known));
    let list = match previous {
        Some(previous)
            if previous.list.len() == turns_of(&prepared).count()
                && previous
                    .list
                    .iter()
                    .zip(turns_of(&prepared))
                    .all(|(a, b)| a.same(b)) =>
        {
            previous.list.clone()
        }
        _ => Arc::new(turns_of(&prepared).cloned().collect()),
    };
    Turns {
        list,
        source: blocks.to_vec(),
        context: Some(context),
        prepared,
        has_sent_prompts: false,
    }
}

fn regroup(
    blocks: &[Arc<Block>],
    start: usize,
    session: &Session,
    previous: &[Arc<PreparedGroup>],
) -> Vec<Arc<PreparedGroup>> {
    let mut groups: Vec<Group> = Vec::new();
    let mut current = Group {
        from: start,
        ..Group::default()
    };
    for (index, block) in blocks.iter().enumerate().skip(start) {
        let Some(user) = UserMessage::new(block.clone()) else {
            current.blocks.push(block.clone());
            continue;
        };
        if is_steer(&user, &current) {
            let at = current.blocks.len();
            current.steers.push(Steer { block: user, at });
            continue;
        }
        if !current.is_empty() {
            groups.push(std::mem::take(&mut current));
        }
        current.from = index;
        current.user = Some(user);
    }
    if !current.is_empty() {
        groups.push(current);
    }
    let known: HashMap<&str, &Turn> = turns_of(previous).map(|turn| (turn.id(), turn)).collect();
    let known_inputs: HashMap<&str, &SegmentInputs> = previous
        .iter()
        .flat_map(|group| &group.inputs)
        .map(|(id, inputs)| (id.as_str(), inputs))
        .collect();
    let running = running_turn_start(blocks, session.busy).is_some();
    let mut prepared = Vec::with_capacity(groups.len());
    let count = groups.len();
    for (index, group) in groups.iter().enumerate() {
        #[cfg(test)]
        super::incremental_tests::prepared();
        let mut turns = Vec::new();
        let mut inputs = HashMap::new();
        let last = index + 1 == count;
        let compact = group
            .user
            .as_ref()
            .is_some_and(|user| is_compaction_turn(user));
        if let Some(user) = &group.user
            && !(compact && !compaction_has_message(user))
            && user.wake.is_none()
        {
            turns.push(Turn::User(user_turn(user, &known)));
        }
        let last_context = last.then(|| LastContext {
            busy: session.busy,
            pending_question: session.pending_question.clone(),
            usage_limit: session.usage_limit.clone(),
            background_tasks: session.background_tasks.clone(),
            background_agents: session.background_agents,
            provider_retry: session.provider_retry.clone(),
        });
        let mut full: Option<Option<AgentTurnView>> = None;
        for segment in 0..=group.steers.len() {
            let before = segment.checked_sub(1).map(|at| &group.steers[at]);
            let after = group.steers.get(segment);
            if let Some(before) = before {
                turns.push(Turn::User(user_turn(&before.block, &known)));
            }
            let first_id = before
                .map(|steer| steer.block.id.as_str())
                .or(group.user.as_ref().map(|user| user.id.as_str()))
                .unwrap_or_else(|| group.blocks[0].id());
            let id = format!("agent:{first_id}");
            let context = SegmentContext {
                harness: session.harness,
                model: session.model.clone(),
                cwd: session.cwd.clone(),
                last: last_context.clone(),
                from: before.map_or(0, |steer| steer.at),
                to: after.map_or(group.blocks.len(), |steer| steer.at),
                continuation: before.is_some(),
                continues: after.is_some(),
            };
            let segment_inputs = SegmentInputs {
                user: group.user.as_ref().map(|user| user.block().clone()),
                blocks: group.blocks.clone(),
                context,
            };
            if let (Some(old @ Turn::Agent(_)), Some(was)) =
                (known.get(id.as_str()), known_inputs.get(id.as_str()))
                && same_user(was.user.as_ref(), segment_inputs.user.as_ref())
                && was.context == segment_inputs.context
                && same_blocks(&was.blocks, &group.blocks)
            {
                turns.push((*old).clone());
                inputs.insert(id, segment_inputs);
                continue;
            }
            let turn = full.get_or_insert_with(|| {
                agent_turn(
                    group.user.as_ref(),
                    &group.blocks,
                    session,
                    last,
                    compact,
                    last && running,
                )
            });
            let Some(turn) = turn else {
                continue;
            };
            let next = if group.steers.is_empty() {
                turn.clone()
            } else {
                let from = segment_inputs.context.from;
                let to = segment_inputs.context.to;
                let blocks = group.blocks[from..to].to_vec();
                let reply = reply_of(
                    &blocks,
                    turn.state == TurnViewState::Running && after.is_none(),
                    failure_of(&group.blocks, turn.state),
                );
                AgentTurnView {
                    id: id.clone(),
                    parts: reply.parts,
                    notices: reply.notices,
                    error: turn.error.clone().map(|error| TurnError {
                        at: reply.failure_at,
                        ..error
                    }),
                    blocks,
                    work_blocks: Some(group.blocks.clone()),
                    streaming: after.is_none() && turn.streaming,
                    continuation: before.is_some(),
                    continues: after.is_some(),
                    ..turn.clone()
                }
            };
            inputs.insert(id, segment_inputs);
            turns.push(Turn::Agent(Arc::new(next)));
        }
        prepared.push(Arc::new(PreparedGroup {
            from: group.from,
            turns,
            inputs,
        }));
    }
    prepared
}
