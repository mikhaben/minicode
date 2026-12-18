#[cfg(all(test, target_os = "macos"))]
use super::feed_perf_tests::stress::PreparationTimings;
use super::items::{
    Inputs, TurnContext, TurnRecord, feed_items, head_items, project_turn, tail_items, tight,
};
use super::*;
use minicode_connection::minicode_protocol::sessions::{QueueStatus, QueuedMessage};
use std::collections::HashSet;
use std::ops::Range;

#[derive(Clone, Debug, PartialEq)]
enum ImageStamp {
    Loading,
    Ready(usize, u32, u32),
    Failed(String),
}

impl ImageStamp {
    fn of(load: &ImageLoad) -> ImageStamp {
        match load {
            ImageLoad::Loading => ImageStamp::Loading,
            ImageLoad::Ready(decoded) => ImageStamp::Ready(
                Arc::as_ptr(&decoded.image) as usize,
                decoded.width.to_bits(),
                decoded.height.to_bits(),
            ),
            ImageLoad::Failed(error) => ImageStamp::Failed(error.clone()),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Whole {
    available: bool,
    folds: Folds,
    environment: String,
    asker: Option<Asker>,
}

#[derive(Clone, Debug, PartialEq)]
struct Reading {
    active: Option<String>,
    retryable: Option<String>,
    disabled: bool,
    limit_held: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Shell {
    ended: Option<String>,
    home_id: Option<String>,
    brief: bool,
    archived: bool,
    resyncing: bool,
    is_home: bool,
    output: Option<(String, Vec<NativeAgent>)>,
    queued: Vec<QueuedMessage>,
    queue_pause: Option<QueuePause>,
    queue_status: Option<QueueStatus>,
    uncertain_queue: Vec<String>,
    busy: bool,
    requests: HashMap<String, RequestOutcome>,
    previews: Option<Result<usize, SharedString>>,
    failure: Option<String>,
}

impl Shell {
    fn of(
        inputs: &Inputs,
        home: &minicode_connection::minicode_protocol::sessions::HostSession,
    ) -> Shell {
        let live = inputs.live;
        let session = &home.session;
        Shell {
            ended: live.ended.clone(),
            home_id: live.home_id().map(str::to_owned),
            brief: inputs.brief,
            archived: home.archived,
            resyncing: live.resyncing,
            is_home: live
                .profile
                .as_ref()
                .and_then(|profile| profile.home.as_ref())
                .is_some_and(|home| Some(home.session_id.as_str()) == live.home_id()),
            output: inputs
                .shown_output
                .map(|id| (id.to_owned(), session.native_agents.clone())),
            queued: session.queued_messages.clone(),
            queue_pause: session.queue_pause,
            queue_status: session.queue_status,
            uncertain_queue: session.uncertain_queue_ids.clone(),
            busy: session.busy,
            requests: live.requests.clone(),
            previews: inputs.previews.as_ref().map(|previews| {
                previews
                    .as_ref()
                    .map(|cards| Rc::as_ptr(cards) as usize)
                    .map_err(Clone::clone)
            }),
            failure: live.failure.clone(),
        }
    }
}

pub(super) struct Prepared {
    whole: Whole,
    shell: Shell,
    reading: Reading,
    pub(super) records: Vec<TurnRecord>,
    head: usize,
    tail: usize,
    images: HashMap<String, ImageStamp>,
}

fn stamps(images: &HashMap<String, ImageLoad>) -> HashMap<String, ImageStamp> {
    images
        .iter()
        .map(|(id, load)| (id.clone(), ImageStamp::of(load)))
        .collect()
}

fn documents_of(items: &[Item]) -> Vec<(String, &str)> {
    items
        .iter()
        .flat_map(|item| match item {
            Item::Reply { id, text } => vec![(id.clone(), text.as_str())],
            Item::Receipts(group) | Item::QueuedReceipts { group, .. } => group
                .receipts
                .iter()
                .filter_map(|receipt| {
                    let body = receipt.body.as_deref()?;
                    Some((receipts::body_key(&group.id, receipt), body))
                })
                .collect(),
            _ => Vec::new(),
        })
        .collect()
}

fn requests_of(items: &[Item]) -> impl Iterator<Item = &Shown> {
    items.iter().filter_map(|item| match item {
        Item::Request(shown) => Some(shown),
        _ => None,
    })
}

#[derive(Default)]
struct Spliced {
    fresh: Vec<Range<usize>>,
    documents: HashSet<String>,
    requests: HashSet<String>,
    scopes_changed: bool,
}

impl Spliced {
    fn shift(&mut self, from: usize, delta: isize) {
        for range in &mut self.fresh {
            if range.start >= from {
                *range = range.start.saturating_add_signed(delta)
                    ..range.end.saturating_add_signed(delta);
            }
        }
    }
}

fn shift_starts(starts: &mut [(String, usize)], delta: isize) {
    for (_, start) in starts {
        *start = start.saturating_add_signed(delta);
    }
}

impl Conversation {
    pub(super) fn follow(&mut self, cx: &mut Context<Conversation>) {
        #[cfg(test)]
        gpui::frame_stats::count("conversation preparations");
        let previews = self.previews.clone();
        let shown_output = self.shown_output.clone();
        let subagents = self.subagents.clone();
        let asker = self.asker.clone();
        let live = self.live.clone();
        let fresh = {
            let inputs = Inputs {
                live: live.read(cx),
                previews: &previews,
                shown_output: shown_output.as_deref(),
                subagents: subagents.as_deref(),
                asker: asker.as_ref(),
                brief: self.brief,
            };
            self.prepare(&inputs)
        };
        if let Some(fresh) = fresh {
            self.tick_labels(cx);
            #[cfg(all(test, target_os = "macos"))]
            let mut timings = PreparationTimings::default();
            self.load_images(&fresh, cx);
            for range in fresh {
                for shown in requests_of(&self.items[range]) {
                    if let Some((actions, _)) = self.actions.get(request_id(&shown.request)) {
                        actions.update(cx, |actions, cx| {
                            actions.set_request(shown.request.clone(), cx);
                            actions.set_pending(shown.blocked, cx);
                        });
                    }
                }
            }
            #[cfg(all(test, target_os = "macos"))]
            timings.record("prepare actions us");
        }
        self.read_place(cx);
        self.try_jump(cx);
        cx.notify();
    }

    fn prepare(&mut self, inputs: &Inputs) -> Option<Vec<Range<usize>>> {
        let live = inputs.live;
        let whole = Whole {
            available: matches!(live.status, Status::Open { .. }),
            folds: self.folds.clone(),
            environment: live.environment().unwrap_or_default().to_owned(),
            asker: inputs.asker.cloned(),
        };
        let incremental = live.home.is_some()
            && self
                .prepared
                .as_ref()
                .is_some_and(|prepared| prepared.whole == whole);
        if incremental {
            self.prepare_changes(inputs)
        } else {
            Some(self.prepare_all(inputs, whole))
        }
    }

    fn prepare_all(&mut self, inputs: &Inputs, whole: Whole) -> Vec<Range<usize>> {
        #[cfg(all(test, target_os = "macos"))]
        let mut timings = PreparationTimings::default();
        let built = feed_items(inputs, &mut self.source_turns);
        #[cfg(all(test, target_os = "macos"))]
        timings.record("prepare items us");
        #[cfg(test)]
        gpui::frame_stats::add("conversation items visited", built.items.len() as u32);
        let scopes_changed = !selection::same_scopes(&self.items, &built.items);
        self.items = built.items;
        if scopes_changed {
            self.selection_scopes = self.selection_scopes().into();
        }
        self.tight = built.tight;
        self.turns = built.turns;
        self.starts = built.starts;
        assert_eq!(
            self.items.len(),
            built.row_sources.len(),
            "feed row source count"
        );
        let folds = &self.folds;
        let available = whole.available;
        self.feed.sync(
            self.items
                .iter()
                .zip(built.row_sources)
                .map(|(item, source)| source_row(item, folds, source, available))
                .collect(),
        );
        #[cfg(all(test, target_os = "macos"))]
        timings.record("prepare rows scopes us");
        let shown: HashSet<&str> = requests_of(&self.items)
            .map(|shown| request_id(&shown.request))
            .collect();
        self.actions.retain(|id, _| shown.contains(id.as_str()));
        let replies = documents_of(&self.items);
        let kept: HashSet<&str> = replies.iter().map(|(id, _)| id.as_str()).collect();
        self.documents.retain(|id, _| kept.contains(id.as_str()));
        prepare_documents(&mut self.documents, replies);
        #[cfg(all(test, target_os = "macos"))]
        timings.record("prepare documents us");
        self.prepared = TurnContext::of(inputs).map(|context| Prepared {
            shell: Shell::of(
                inputs,
                inputs
                    .live
                    .home
                    .as_ref()
                    .expect("a turn context has a home"),
            ),
            reading: Reading::of(&context),
            whole,
            records: built.records,
            head: self.starts.first().map_or(built.tail, |(_, start)| *start),
            tail: built.tail,
            images: stamps(&inputs.live.images),
        });
        std::iter::once(0..self.items.len()).collect()
    }

    fn prepare_changes(&mut self, inputs: &Inputs) -> Option<Vec<Range<usize>>> {
        #[cfg(all(test, target_os = "macos"))]
        let mut timings = PreparationTimings::default();
        let live = inputs.live;
        let home = live
            .home
            .as_ref()
            .expect("incremental preparation has a home");
        let mut prepared = self.prepared.take().expect("incremental preparation");
        let (turns, changes) = self.source_turns.group(&home.session);
        let revised = self.source_turns.prepare(&home.session.native_agents);
        #[cfg(all(test, target_os = "macos"))]
        timings.record("items grouping us");
        let context = TurnContext::of(inputs).expect("a home gives a turn context");
        let reading = Reading::of(&context);
        let images = stamps(&live.images);
        let changed_images: HashSet<&str> = images
            .iter()
            .filter(|(id, stamp)| prepared.images.get(*id) != Some(stamp))
            .map(|(id, _)| id.as_str())
            .chain(
                prepared
                    .images
                    .keys()
                    .filter(|id| !images.contains_key(*id))
                    .map(String::as_str),
            )
            .collect();
        let mut segments = Vec::new();
        if !changes.old.is_empty() || !changes.new.is_empty() {
            segments.push((changes.old.clone(), changes.new.clone()));
        }
        for at in (0..changes.new.start).chain(changes.new.end..turns.len()) {
            let old = if at < changes.new.start {
                at
            } else {
                at - changes.new.end + changes.old.end
            };
            let revised = matches!(&turns[at], Turn::Agent(agent) if revised.contains(&agent.id));
            if revised
                || prepared.records[old].dirty(
                    &prepared.reading,
                    &reading,
                    &context,
                    live,
                    &changed_images,
                )
            {
                segments.push((old..old + 1, at..at + 1));
            }
        }
        segments.sort_by_key(|(_, new)| new.start);
        segments.dedup_by(|next, kept| {
            let joined = next.0.start <= kept.0.end && next.1.start <= kept.1.end;
            if joined {
                kept.0.end = kept.0.end.max(next.0.end);
                kept.1.end = kept.1.end.max(next.1.end);
            }
            joined
        });
        let shell = Shell::of(inputs, home);
        let shell_changed = shell != prepared.shell || !changed_images.is_empty();
        self.turns = turns.clone();
        if segments.is_empty() && !shell_changed {
            prepared.reading = reading;
            self.prepared = Some(prepared);
            return None;
        }
        let available = context.available;
        let mut spliced = Spliced::default();
        let tail = self.items.len();
        let ended = tail_items(inputs, turns.is_empty());
        let sources = vec![None; ended.len()];
        self.splice(prepared.tail..tail, ended, sources, available, &mut spliced);
        for (old, new) in segments.into_iter().rev() {
            let start = self
                .starts
                .get(old.start)
                .map_or(prepared.tail, |(_, start)| *start);
            let end = self
                .starts
                .get(old.end)
                .map_or(prepared.tail, |(_, start)| *start);
            let mut items = Vec::new();
            let mut sources = Vec::new();
            let mut records = Vec::new();
            let mut starts = Vec::new();
            for turn in &turns[new.clone()] {
                starts.push((turn.id().to_owned(), start + items.len()));
                let (record, source) = project_turn(turn, &context, &self.source_turns, &mut items);
                sources.resize(items.len(), Some(source));
                records.push(record);
            }
            let delta = self.splice(start..end, items, sources, available, &mut spliced);
            self.starts.splice(old.clone(), starts);
            prepared.records.splice(old.clone(), records);
            shift_starts(&mut self.starts[old.start + new.len()..], delta);
            prepared.tail = prepared.tail.saturating_add_signed(delta);
        }
        #[cfg(all(test, target_os = "macos"))]
        timings.record("items projection us");
        let opened = head_items(live, inputs.brief);
        let sources = vec![None; opened.len()];
        let delta = self.splice(0..prepared.head, opened, sources, available, &mut spliced);
        shift_starts(&mut self.starts, delta);
        prepared.head = prepared.head.saturating_add_signed(delta);
        prepared.tail = prepared.tail.saturating_add_signed(delta);
        self.tight = tight(self.items.len(), &self.starts, prepared.tail);
        if spliced.scopes_changed {
            self.selection_scopes = self.selection_scopes().into();
        }
        #[cfg(all(test, target_os = "macos"))]
        timings.record("prepare rows scopes us");
        let mut added = Vec::new();
        let mut shown = HashSet::new();
        for range in &spliced.fresh {
            added.extend(documents_of(&self.items[range.clone()]));
            shown.extend(
                requests_of(&self.items[range.clone()])
                    .map(|shown| request_id(&shown.request).to_owned()),
            );
        }
        let kept: HashSet<&str> = added.iter().map(|(id, _)| id.as_str()).collect();
        self.documents
            .retain(|id, _| !spliced.documents.contains(id) || kept.contains(id.as_str()));
        prepare_documents(&mut self.documents, added);
        self.actions
            .retain(|id, _| !spliced.requests.contains(id) || shown.contains(id));
        #[cfg(all(test, target_os = "macos"))]
        timings.record("prepare documents us");
        prepared.shell = shell;
        prepared.reading = reading;
        prepared.images = images;
        self.prepared = Some(prepared);
        Some(spliced.fresh)
    }

    fn splice(
        &mut self,
        range: Range<usize>,
        items: Vec<Item>,
        sources: Vec<Option<RowSource>>,
        available: bool,
        spliced: &mut Spliced,
    ) -> isize {
        #[cfg(test)]
        gpui::frame_stats::add("conversation items visited", items.len() as u32);
        let old = &self.items[range.clone()];
        spliced.scopes_changed |= !selection::same_scopes(old, &items);
        spliced
            .documents
            .extend(documents_of(old).into_iter().map(|(id, _)| id));
        spliced
            .requests
            .extend(requests_of(old).map(|shown| request_id(&shown.request).to_owned()));
        let folds = &self.folds;
        let rows = items
            .iter()
            .zip(sources)
            .map(|(item, source)| source_row(item, folds, source, available))
            .collect();
        self.feed.splice(range.clone(), rows);
        let delta = items.len() as isize - range.len() as isize;
        let fresh = range.start..range.start + items.len();
        self.items.splice(range.clone(), items);
        spliced.shift(range.end, delta);
        spliced.fresh.push(fresh);
        delta
    }

    fn load_images(&self, fresh: &[Range<usize>], cx: &mut Context<Conversation>) {
        let images = &self.live.read(cx).images;
        let wanted: Vec<(String, u64)> = fresh
            .iter()
            .flat_map(|range| &self.items[range.clone()])
            .flat_map(|item| match item {
                Item::Image { file, .. } => std::slice::from_ref(file),
                Item::Block(_, files) | Item::Queued { files, .. } => files.as_slice(),
                _ => &[],
            })
            .filter(|file| matches!(file.photo, Photo::Loading))
            .filter_map(|file| file.file.photo_blob().map(|blob| (blob, file.file.size)))
            .filter(|(blob, _)| !images.contains_key(*blob))
            .map(|(blob, size)| (blob.to_owned(), size))
            .collect();
        if wanted.is_empty() {
            return;
        }
        self.live.update(cx, |live, cx| {
            for (blob, size) in &wanted {
                live.load_image(blob, *size, cx);
            }
        });
    }
}

impl Prepared {
    pub(super) fn tickers(&self) -> impl Iterator<Item = (String, WorkStatus)> + '_ {
        self.records
            .iter()
            .filter_map(|record| record.ticker.clone())
    }
}

impl Reading {
    fn of(context: &TurnContext) -> Reading {
        Reading {
            active: context.active.map(str::to_owned),
            retryable: context.retryable.map(str::to_owned),
            disabled: context.disabled,
            limit_held: context.limit_held,
        }
    }
}

impl TurnRecord {
    fn dirty(
        &self,
        was: &Reading,
        now: &Reading,
        context: &TurnContext,
        live: &Live,
        images: &HashSet<&str>,
    ) -> bool {
        let retry_moved = was.retryable != now.retryable
            && self.user.is_some()
            && (self.user == was.retryable || self.user == now.retryable);
        self.requests
            .iter()
            .any(|(id, seen)| live.requests.get(id) != seen.as_ref())
            || (!self.requests.is_empty() && was.active != now.active)
            || (self.failed && (was.disabled != now.disabled || was.retryable != now.retryable))
            || retry_moved
            || (self.limit && was.limit_held != now.limit_held)
            || self
                .pill
                .as_ref()
                .is_some_and(|(key, rows)| context.pill(key) != rows.as_deref())
            || self.blobs.iter().any(|blob| images.contains(blob.as_str()))
    }
}

fn prepare_documents(documents: &mut HashMap<String, Document>, replies: Vec<(String, &str)>) {
    for (id, text) in replies {
        let document = documents.entry(id).or_default();
        if document.text() != text {
            document.set_text(text);
            #[cfg(test)]
            {
                gpui::frame_stats::count("documents parsed");
                gpui::frame_stats::add("markdown parse bytes", document.last_parse_bytes() as u32);
            }
        }
    }
}
