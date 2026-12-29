mod button;
mod commands;
mod drag;
mod editor;
mod files;
mod incoming;
mod input;
#[cfg(test)]
mod queue_drag_tests;
#[cfg(test)]
mod resume_tests;
mod send;
mod sending;
mod view;
mod visibility;

use super::Composer;
use crate::machine::Machine;
use gpui::{App, AppContext, Context, Entity, Global, Subscription, WeakEntity};
use minicode_app_client::rules::follow_up::EditHold;
use minicode_app_client::rules::session_turns::is_compacting_session;
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::sessions::{
    Block, HostSession, QueuePause, QueueStatus, QueuedMessage,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Mount {
    pub(in crate::composer) queue: Option<Entity<Queue>>,
    observed: Option<Subscription>,
    _release: Option<Subscription>,
}

#[derive(Default)]
struct Kept(HashMap<(MachineId, String), Entity<Queue>>);
impl Global for Kept {}

impl Mount {
    pub fn new(cx: &mut Context<Composer>) -> Self {
        Self {
            _release: Some(cx.on_release(|composer, cx| {
                composer.release_media(cx);
                if let Some(queue) = &composer.backend_queue.queue {
                    queue.update(cx, |queue, cx| queue.leave(cx));
                }
            })),
            ..Self::default()
        }
    }
}

pub(crate) struct Queue {
    outgoing: Vec<super::delivery::SendingRow>,
    machine: Machine,
    session_id: String,
    composer: WeakEntity<Composer>,
    source: HostSession,
    pending: HashSet<String>,
    failures: HashMap<String, String>,
    uncertain: HashMap<String, (commands::Action, String)>,
    steering: HashSet<String>,
    forcing: HashSet<String>,
    pub(in crate::composer) images: HashMap<String, minicode_ui::photos::ImageLoad>,
    edit: Option<editor::Edit>,
    drag: drag::QueueDrag,
    note: Option<String>,
    next_edit: Option<(QueuedMessage, gpui::AnyWindowHandle)>,
    next_recall: Option<(
        String,
        Vec<minicode_connection::minicode_protocol::sessions::Attachment>,
    )>,
    epoch: u64,
    was_online: bool,
    visible: bool,
    reasked: Option<(u64, Option<String>)>,
    saved: Option<String>,
    _flash: Option<gpui::Task<()>>,
    _release: Subscription,
    _status: Subscription,
}

impl Composer {
    #[cfg(test)]
    pub(crate) fn queue_source<'a>(&self, cx: &'a App) -> Option<&'a HostSession> {
        let queue = self.backend_queue.queue.as_ref()?;
        Some(&queue.read(cx).source)
    }

    pub(crate) fn follow_grown_text(
        &mut self,
        host: &HostSession,
        grown: &[Arc<Block>],
        cx: &mut Context<Self>,
    ) {
        match self.backend_queue.queue.clone() {
            Some(queue) => queue.update(cx, |queue, cx| {
                let before = queue.drawn();
                if !crate::live::follow_grown_text(&mut queue.source, host, grown) {
                    queue.source = host.clone();
                }
                queue.follow_source(before, host, cx);
            }),
            None => self.follow_backend_queue(host, cx),
        }
    }

    pub(crate) fn follow_backend_queue(&mut self, host: &HostSession, cx: &mut Context<Self>) {
        if let Some(queue) = self.backend_queue.queue.clone() {
            queue.update(cx, |queue, cx| queue.sync(host, cx));
            return;
        }
        let machine = self.machine.clone();
        let composer = cx.weak_entity();
        let owner = composer.clone();
        let key = (machine.id.clone(), host.session.id.clone());
        let kept = cx.default_global::<Kept>().0.get(&key).cloned();
        let queue = kept.unwrap_or_else(|| {
            cx.new(|cx| {
                let status = cx.observe(&machine.machines, |queue: &mut Queue, _, cx| {
                    queue.connection_changed(cx)
                });
                let release = cx.on_release(|queue: &mut Queue, cx| {
                    for (_, load) in queue.images.drain() {
                        if let minicode_ui::photos::ImageLoad::Ready(photo) = load {
                            photo.release_from_atlas(cx);
                        }
                    }
                });
                Queue {
                    outgoing: Vec::new(),
                    machine,
                    session_id: host.session.id.clone(),
                    composer,
                    source: host.clone(),
                    pending: HashSet::new(),
                    failures: HashMap::new(),
                    uncertain: HashMap::new(),
                    steering: HashSet::new(),
                    forcing: HashSet::new(),
                    images: HashMap::new(),
                    edit: None,
                    drag: drag::QueueDrag::default(),
                    note: None,
                    next_edit: None,
                    next_recall: None,
                    epoch: 0,
                    was_online: crate::settings::remaining::online(&self.machine, cx),
                    visible: false,
                    reasked: None,
                    saved: None,
                    _flash: None,
                    _release: release,
                    _status: status,
                }
            })
        });
        queue.update(cx, |queue, cx| {
            queue.composer = owner;
            queue.sync(host, cx);
        });
        self.backend_queue.observed = Some(cx.observe(&queue, |_, _, cx| {
            cx.emit(super::ComposerEvent::QueueStateChanged);
            cx.notify();
        }));
        self.backend_queue.queue = Some(queue);
    }
}

#[derive(PartialEq)]
struct DrawnEdit {
    id: String,
    gone: bool,
    hold: EditHold<u64>,
    saving: bool,
    error: Option<String>,
    new_send: Option<(String, u64, bool)>,
}

#[derive(PartialEq)]
struct Drawn {
    queued: Vec<QueuedMessage>,
    busy: bool,
    compacting: bool,
    uncertain: Vec<String>,
    status: Option<QueueStatus>,
    pause: Option<QueuePause>,
    harness: HarnessId,
    editing: Option<String>,
    waiting: Vec<super::delivery::SendingRow>,
    steering: Vec<String>,
    forcing: Vec<String>,
    images: Vec<String>,
    edit: Option<DrawnEdit>,
}

fn sorted<'a>(items: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    let mut items: Vec<String> = items.into_iter().cloned().collect();
    items.sort();
    items
}

impl Queue {
    fn drawn(&self) -> Option<Drawn> {
        if self.edit.is_none() && !self.card_visible() {
            return None;
        }
        let session = &self.source.session;
        Some(Drawn {
            queued: session.queued_messages.clone(),
            busy: session.busy,
            compacting: is_compacting_session(&self.source),
            uncertain: session.uncertain_queue_ids.clone(),
            status: session.queue_status,
            pause: session.queue_pause,
            harness: session.harness,
            editing: session.editing_queued_message_id.clone(),
            waiting: self.waiting_rows(),
            steering: sorted(&self.steering),
            forcing: sorted(&self.forcing),
            images: sorted(self.images.keys()),
            edit: self.edit.as_ref().map(|edit| DrawnEdit {
                id: edit.message.id.clone(),
                gone: edit.gone,
                hold: edit.hold.clone(),
                saving: edit.saving,
                error: edit.error.clone(),
                new_send: edit
                    .new_send
                    .as_ref()
                    .map(|sent| (sent.id.clone(), sent.revision, sent.returned)),
            }),
        })
    }

    fn keep(&self, cx: &mut Context<Self>) {
        let entity = cx.entity();
        cx.default_global::<Kept>()
            .0
            .insert((self.machine.id.clone(), self.session_id.clone()), entity);
    }

    fn forget_if_settled(&self, cx: &mut Context<Self>) {
        if self.edit.is_none() && self.pending.is_empty() && self.uncertain.is_empty() {
            cx.default_global::<Kept>()
                .0
                .remove(&(self.machine.id.clone(), self.session_id.clone()));
        }
    }
    fn sync(&mut self, host: &HostSession, cx: &mut Context<Self>) {
        let before = self.drawn();
        self.source = host.clone();
        self.follow_source(before, host, cx);
    }

    fn follow_source(&mut self, before: Option<Drawn>, host: &HostSession, cx: &mut Context<Self>) {
        let ids: HashSet<_> = host
            .session
            .queued_messages
            .iter()
            .map(|row| row.id.clone())
            .collect();
        self.steering.retain(|id| ids.contains(id));
        self.forcing.retain(|id| ids.contains(id));
        self.sync_new_send(cx);
        if let Some(edit) = &self.edit {
            edit.input
                .update(cx, |input, cx| input.follow_session(host, cx));
        }
        self.sync_edit(cx);
        self.load_files(cx);
        let followed = self.follow_drag(cx);
        if followed || self.drawn() != before {
            cx.notify();
        }
    }

    fn online(&self, cx: &App) -> bool {
        crate::settings::remaining::online(&self.machine, cx)
    }

    fn uncertain_message(&self, id: &str) -> bool {
        self.source
            .session
            .uncertain_queue_ids
            .iter()
            .any(|queued| queued == id)
    }
}
