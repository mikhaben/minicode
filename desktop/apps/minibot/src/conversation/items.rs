#[cfg(all(test, target_os = "macos"))]
use super::feed_perf_tests::stress::PreparationTimings;
use super::*;

pub(super) fn holds(turn: &Turn, block_id: &str) -> bool {
    match turn {
        Turn::User(user) => user.block.block().id() == block_id,
        Turn::Agent(agent) => {
            agent
                .user
                .as_ref()
                .is_some_and(|user| user.block().id() == block_id)
                || agent.blocks.iter().any(|block| block.id() == block_id)
                || agent
                    .work_blocks
                    .as_ref()
                    .is_some_and(|blocks| blocks.iter().any(|block| block.id() == block_id))
        }
    }
}

pub(super) fn opening_row(
    turns: &[Turn],
    starts: &[(String, usize)],
    seen: Option<i64>,
) -> Option<usize> {
    let turn = first_unread_turn(turns, seen)?;
    starts
        .iter()
        .find(|(id, _)| id == turn.id())
        .map(|(_, index)| *index)
}

fn agent_entries(
    agent: &AgentTurnView,
    activity: &TurnActivity,
    available: bool,
    images: &HashMap<String, ImageLoad>,
    pill: Option<&[SubagentRow]>,
    items: &mut Vec<Item>,
) {
    if let Some(wake) = &agent.wake {
        items.push(Item::TurnNote {
            id: format!("{}:wake", agent.id),
            text: wake_line(wake).into(),
        });
    }
    if agent.compact
        && !agent.continuation
        && let Some(Block::User(block)) = agent.user.as_ref().map(|user| user.block().as_ref())
        && let Some(line) = compaction_line(block, agent.state == TurnViewState::Running)
    {
        items.push(Item::TurnNote {
            id: format!("{}:compaction", agent.id),
            text: line.into(),
        });
    }
    let count = activity.entries.len();
    let pill_after = activity
        .entries
        .iter()
        .rposition(|entry| matches!(entry, TurnEntry::Batch(_)))
        .filter(|_| activity.live.is_none())
        .unwrap_or(count.saturating_sub(1));
    let mut pill = pill.map(|rows| Item::Subagents {
        turn: agent.id.clone(),
        rows: rows.to_vec(),
    });
    for (index, entry) in activity.entries.iter().enumerate() {
        items.push(match entry {
            TurnEntry::Part(ReplyPart::Markdown { id, text, .. }) => {
                #[cfg(test)]
                {
                    gpui::frame_stats::count("reply row text copies");
                    gpui::frame_stats::add("reply row copied bytes", text.len() as u32);
                }
                Item::Reply {
                    id: id.clone(),
                    text: text.clone(),
                }
            }
            TurnEntry::Part(ReplyPart::Tasks { block, .. }) => Item::Tasks(block.clone()),
            TurnEntry::Part(ReplyPart::Visual { block, .. }) => Item::Visual(block.clone()),
            TurnEntry::Part(ReplyPart::Image { id, block }) => {
                let Block::Image(ImageBlock { image, .. }) = block.as_ref() else {
                    continue;
                };
                Item::Image {
                    id: id.clone(),
                    file: File::new(FileRef::of_image(image), images),
                }
            }
            TurnEntry::Batch(batch) => {
                #[cfg(test)]
                gpui::frame_stats::count("batch row payload copies");
                Item::Batch(batch.clone())
            }
            TurnEntry::Background(row) => {
                let mut row = row.clone();
                if !available {
                    row.view.work.live = false;
                    row.view.work.wave = false;
                }
                Item::Background(row)
            }
        });
        if index == pill_after {
            items.extend(pill.take());
        }
    }
    items.extend(pill);
    if let Some(steps) = &activity.live {
        let mut view = activity.status.clone();
        if !available {
            view.work.live = false;
            view.work.wave = false;
        }
        items.push(Item::Live {
            turn: agent.id.clone(),
            view,
            steps: steps.clone(),
        });
    }
}

pub(super) struct Inputs<'a> {
    pub(super) live: &'a Live,
    pub(super) previews: &'a Previews,
    pub(super) shown_output: Option<&'a str>,
    pub(super) subagents: Option<&'a FeedSubagents>,
    pub(super) asker: Option<&'a Asker>,
    pub(super) brief: bool,
}

pub(super) struct TurnContext<'a> {
    live: &'a Live,
    pub(super) available: bool,
    pub(super) active: Option<&'a str>,
    pub(super) retryable: Option<&'a str>,
    pub(super) disabled: bool,
    pub(super) limit_held: bool,
    pub(super) environment: &'a str,
    pub(super) subagents: Option<&'a FeedSubagents>,
    pub(super) asker: Option<&'a Asker>,
    pub(super) tz: jiff::tz::TimeZone,
    pub(super) dates: Rc<dyn minicode_app_client::rules::time::DateText>,
}

impl<'a> TurnContext<'a> {
    pub(super) fn of(inputs: &Inputs<'a>) -> Option<TurnContext<'a>> {
        let live = inputs.live;
        let home = live.home.as_ref()?;
        let available = matches!(live.status, Status::Open { .. });
        let ready = available && !home.archived && home.session.parent_session_id.is_none();
        Some(TurnContext {
            live,
            available,
            active: live.active_run(),
            retryable: retryable_turn_id(Some(home), ready),
            disabled: !available || live.resending(),
            limit_held: live.requests.get(USAGE_LIMIT).is_some_and(|outcome| {
                matches!(
                    outcome,
                    RequestOutcome::Pending | RequestOutcome::Uncertain { .. }
                )
            }),
            environment: live.environment().unwrap_or_default(),
            subagents: inputs.subagents,
            asker: inputs.asker,
            tz: jiff::tz::TimeZone::system(),
            dates: minicode_ui::dates::system_dates(),
        })
    }

    pub(super) fn pill(&self, key: &str) -> Option<&'a [SubagentRow]> {
        self.subagents
            .and_then(|feed| feed.by_turn.get(key))
            .map(Vec::as_slice)
    }

    fn shown(&self, request: TurnRequest) -> Option<Item> {
        let outcome = self.live.requests.get(request_id(&request)).cloned();
        if outcome == Some(RequestOutcome::Gone) {
            return None;
        }
        let held = outcome.as_ref().is_some_and(RequestOutcome::holds);
        let blocked =
            !self.available || self.active.is_none() || request.run_id() != self.active || held;
        Some(Item::Request(Shown {
            request,
            available: self.available,
            blocked,
            outcome,
        }))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct TurnRecord {
    pub(super) requests: Vec<(String, Option<RequestOutcome>)>,
    pub(super) user: Option<String>,
    pub(super) failed: bool,
    pub(super) limit: bool,
    pub(super) pill: Option<(String, Option<Vec<SubagentRow>>)>,
    pub(super) blobs: Vec<String>,
    pub(super) ticker: Option<(String, WorkStatus)>,
}

fn record_files(record: &mut TurnRecord, files: &[File]) {
    record.blobs.extend(
        files
            .iter()
            .filter_map(|file| file.file.photo_blob().map(str::to_owned)),
    );
}

pub(super) fn project_turn(
    turn: &Turn,
    context: &TurnContext,
    source_turns: &SourceTurns,
    items: &mut Vec<Item>,
) -> (TurnRecord, RowSource) {
    let mut record = TurnRecord::default();
    let first = items.len();
    let source = match turn {
        Turn::User(user) => RowSource::User(Arc::as_ptr(user) as usize),
        Turn::Agent(agent) => RowSource::Agent {
            source: Arc::as_ptr(agent) as usize,
            activity: source_turns.revision(&agent.id),
        },
    };
    match turn {
        Turn::User(user) => {
            record.user = Some(user.block.id.clone());
            let block = user.block.block().clone();
            let message = user
                .envelope
                .as_ref()
                .filter(|envelope| envelope.kind == EnvelopeKind::Message);
            if let Some(receipts) = agent_receipts(&user.block.agent_messages) {
                items.push(Item::Receipts(Group {
                    id: user.block.id.clone(),
                    receipts,
                    queued: false,
                }));
                items.extend(foot::user_item(user, foot::FootKind::Incoming, context));
            } else if let Some(envelope) = message {
                let asker = context.asker;
                items.push(Item::Asked {
                    id: user.block.id.clone(),
                    asked: Asked {
                        face: match (&envelope.automation, asker) {
                            (Some(_), _) => AskedFace::Automation,
                            (None, Some(asker)) if asker.session_id == envelope.from => asker.face,
                            (None, _) => AskedFace::Session(session_tone(&envelope.from)),
                        },
                        name: match (&envelope.automation, asker) {
                            (Some(automation), _) => automation.name.clone(),
                            (None, Some(asker)) if asker.session_id == envelope.from => {
                                asker.name.clone()
                            }
                            (None, _) => ANOTHER_SESSION.to_owned(),
                        },
                        text: minicode_app_client::rules::automation_mentions::readable_text(
                            &user.copy_text,
                        ),
                    },
                });
                items.extend(foot::user_item(user, foot::FootKind::Incoming, context));
            } else {
                let files: Vec<File> = match block.as_ref() {
                    Block::User(user) => user
                        .attachments
                        .iter()
                        .enumerate()
                        .map(|(index, attachment)| {
                            let file =
                                FileRef::of_attachment(attachment, index, context.environment);
                            File::new(file, &context.live.images)
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                record_files(&mut record, &files);
                items.push(Item::Block(block, files));
                items.extend(foot::user_item(user, foot::FootKind::Sent, context));
            }
        }
        Turn::Agent(agent) => {
            record.user = agent.user.as_ref().map(|user| user.id.clone());
            let key = agent
                .user
                .as_ref()
                .filter(|_| !agent.continues)
                .map(|user| user.id.clone());
            let pill = key.as_deref().and_then(|key| context.pill(key));
            record.pill = key.map(|key| (key, pill.map(<[SubagentRow]>::to_vec)));
            agent_entries(
                agent,
                source_turns.activity(&agent.id),
                context.available,
                &context.live.images,
                pill,
                items,
            );
            if !agent.continues {
                for notice in &agent.notices {
                    items.push(match notice.kind {
                        TurnNoticeKind::Interrupt => Item::TurnNote {
                            id: notice.id.clone(),
                            text: notice.text.clone().into(),
                        },
                        TurnNoticeKind::Error => Item::Notice {
                            id: notice.id.clone(),
                            text: notice.text.clone().into(),
                        },
                    });
                }
                items.extend(foot::agent_item(agent, context));
                if let Some(card) = turn_error_card(agent, context.retryable) {
                    record.failed = true;
                    let title = if card.start_timed_out && !card.not_sent {
                        format!(
                            "{} didn’t start",
                            harness_title_text(agent.harness.as_str())
                        )
                    } else {
                        card.title
                    };
                    items.push(Item::Failed(Box::new(Failed {
                        turn: agent.id.clone(),
                        title,
                        message: card.message.to_owned(),
                        detail: card.detail.map(str::to_owned),
                        retry: card.retry,
                        not_sent: card.not_sent,
                        disabled: context.disabled,
                        resend: agent
                            .user
                            .as_ref()
                            .map(|user| (user.text.clone(), user.attachments.clone())),
                    })));
                }
                if let Some(limit) = &agent.limit {
                    record.limit = true;
                    items.push(Item::Limit {
                        turn: agent.id.clone(),
                        harness: agent.harness.as_str().to_owned(),
                        limit: limit.clone(),
                        disabled: !context.available || context.limit_held,
                    });
                }
                if agent.auth_required {
                    items.push(Item::Alert(agent.id.clone()));
                }
                if let Some(request) = agent.request.clone() {
                    let id = request_id(&request).to_owned();
                    record
                        .requests
                        .push((id.clone(), context.live.requests.get(&id).cloned()));
                    items.extend(context.shown(request));
                }
            }
        }
    }
    for item in &items[first..] {
        match item {
            Item::Image { file, .. } => record_files(&mut record, std::slice::from_ref(file)),
            Item::Live { turn, view, .. } => {
                record.ticker = Some((turn.clone(), view.work.clone()));
            }
            _ => {}
        }
    }
    (record, source)
}

pub(super) fn head_items(live: &Live, brief: bool) -> Vec<Item> {
    let mut items = vec![Item::Top];
    if let Some(reason) = &live.ended {
        items.push(Item::ReadFailed {
            reason: reason.clone(),
            loaded: live.home.is_some(),
        });
    } else if live.home.is_none() && live.home_id().is_some() {
        items.push(Item::Skeleton);
    }
    let Some(home) = &live.home else {
        if brief {
            items.push(Item::Brief);
        }
        return items;
    };
    if home.archived {
        items.push(Item::Archived);
    }
    if brief {
        items.push(Item::Brief);
    }
    for key in [ARCHIVE, STOP] {
        if let Some(outcome) = live.requests.get(key)
            && *outcome != RequestOutcome::Refused(SESSION_WORKING.to_owned())
        {
            items.push(Item::Operation(key, outcome.clone()));
        }
    }
    items
}

pub(super) fn tail_items(inputs: &Inputs, no_turns: bool) -> Vec<Item> {
    let live = inputs.live;
    let mut items = Vec::new();
    if let Some(home) = &live.home {
        let session = &home.session;
        let available = matches!(live.status, Status::Open { .. });
        if let Some(id) = inputs.shown_output {
            items.push(Item::Output {
                id: id.to_owned(),
                output: background_output(&session.blocks, Some(&session.native_agents), id),
                read: match (&live.ended, live.resyncing) {
                    (Some(reason), _) => OutputRead::Failed(reason.clone()),
                    (None, true) => OutputRead::Resyncing,
                    (None, false) if !available => OutputRead::Offline,
                    (None, false) => OutputRead::Live,
                },
            });
        }
        let is_home = live
            .profile
            .as_ref()
            .and_then(|profile| profile.home.as_ref())
            .is_some_and(|home| Some(home.session_id.as_str()) == live.home_id());
        if available
            && live.ended.is_none()
            && !is_home
            && no_turns
            && session.queued_messages.is_empty()
        {
            items.push(Item::Empty);
        }
        queue_items(live, available, &mut items);
        if let Some(reported) = inputs.asker.and_then(|asker| asker.reported.as_ref()) {
            items.push(Item::Reported(reported.block.clone()));
        }
        match inputs.previews {
            Some(Ok(_)) => items.extend(CARD_KINDS.map(Item::Card)),
            Some(Err(error)) => items.push(Item::Note(error.clone())),
            None => {}
        }
    }
    if let Some(failure) = &live.failure {
        items.push(Item::Note(failure.clone().into()));
    }
    items.push(Item::Bottom);
    items
}

pub(super) fn tight(len: usize, starts: &[(String, usize)], tail: usize) -> Vec<bool> {
    let mut tight = vec![false; len];
    if starts.is_empty() {
        return tight;
    }
    tight[1..tail].fill(true);
    let ends = starts.iter().skip(1).map(|(_, start)| *start).chain([tail]);
    for end in ends {
        tight[end - 1] = false;
    }
    tight
}

#[cfg(test)]
pub(super) fn items(
    live: &Live,
    previews: &Previews,
    shown_output: Option<&str>,
    subagents: Option<&FeedSubagents>,
    asker: Option<&Asker>,
) -> Built {
    feed_items(
        &Inputs {
            live,
            previews,
            shown_output,
            subagents,
            asker,
            brief: false,
        },
        &mut SourceTurns::default(),
    )
}

pub(super) fn feed_items(inputs: &Inputs, source_turns: &mut SourceTurns) -> Built {
    let mut items = head_items(inputs.live, inputs.brief);
    let mut row_sources = vec![None; items.len()];
    let mut records = Vec::new();
    let mut turns = Arc::default();
    let mut starts = Vec::new();
    if let Some(context) = TurnContext::of(inputs) {
        let session = &inputs
            .live
            .home
            .as_ref()
            .expect("a turn context has a home")
            .session;
        #[cfg(all(test, target_os = "macos"))]
        let mut timings = PreparationTimings::default();
        turns = source_turns.group(session).0;
        #[cfg(all(test, target_os = "macos"))]
        timings.record("items grouping us");
        source_turns.prepare(&session.native_agents);
        for turn in turns.iter() {
            starts.push((turn.id().to_owned(), items.len()));
            let (record, source) = project_turn(turn, &context, source_turns, &mut items);
            row_sources.resize(items.len(), Some(source));
            records.push(record);
        }
        #[cfg(all(test, target_os = "macos"))]
        timings.record("items projection us");
    } else {
        source_turns.clear();
    }
    let tail = items.len();
    items.extend(tail_items(inputs, turns.is_empty()));
    row_sources.resize(items.len(), None);
    Built {
        tight: tight(items.len(), &starts, tail),
        items,
        row_sources,
        turns,
        starts,
        records,
        tail,
    }
}

fn queue_action(live: &Live, act: Act, available: bool) -> Action {
    let key = match &act {
        Act::Discard(queue_id) => queue_key(queue_id),
        Act::Resume => QUEUE_RESUME.to_owned(),
    };
    let outcome = live.requests.get(&key).cloned();
    Action {
        act,
        enabled: available && !outcome.as_ref().is_some_and(RequestOutcome::holds),
        key,
        outcome,
    }
}

fn queue_items(live: &Live, available: bool, items: &mut Vec<Item>) {
    let Some(home) = &live.home else { return };
    let session = &home.session;
    let environment = live.environment().unwrap_or_default();
    let paused = queue_paused(session);
    let editing = session.queue_pause == Some(QueuePause::Edit);
    let discard = |id: &str| queue_action(live, Act::Discard(id.to_owned()), available);
    let mut held = false;
    for (index, message) in session.queued_messages.iter().enumerate() {
        let steered = agent_steers(message, session);
        if let Some(automation) = queued_automation(message, session) {
            held |= !steered;
            items.push(Item::QueuedAutomation {
                id: message.id.clone(),
                discard: automation.discardable.then(|| discard(&message.id)),
                automation,
            });
        } else if let Some(receipts) = agent_receipts(&message.agent_messages) {
            held |= !steered;
            items.push(Item::QueuedReceipts {
                group: Group {
                    id: message.id.clone(),
                    receipts,
                    queued: !steered,
                },
                discard: (paused && !steered).then(|| discard(&message.id)),
            });
        } else {
            items.push(Item::Queued {
                id: message.id.clone(),
                copy: {
                    let copy = queued_message_copy(message, paused);
                    QueuedCopy {
                        text: minicode_app_client::rules::automation_mentions::readable_text(
                            &copy.text,
                        ),
                        ..copy
                    }
                },
                files: message
                    .attachments
                    .iter()
                    .enumerate()
                    .map(|(index, attachment)| {
                        File::new(
                            FileRef::of_attachment(attachment, index, environment),
                            &live.images,
                        )
                    })
                    .collect(),
                discard: (editing && index == 0).then(|| discard(&message.id)),
            });
        }
    }
    if paused && (editing && !session.queued_messages.is_empty() || held) {
        items.push(Item::QueuePause(queue_action(live, Act::Resume, available)));
    }
}
