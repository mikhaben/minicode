use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::time::Duration;

use crate::markdown::{LinkReferences, LinkStatus, LinkTone};
use gpui::{App, Context, Entity, SharedString, WeakEntity, Window};
use minicode_connection::machines::{MachineId, Machines};
use minicode_protocol::common::ForgeId;
use minicode_protocol::inbox::{
    CheckState, GithubChecks, GithubPrChecksParams, InboxGithubPrChecks, InboxItem, InboxItemGet,
    InboxItemParams, ItemRef, WorkItemKind as InboxKind,
};
use minicode_protocol::sessions::WorkItemKind;

use super::GithubPreview;

pub const STATUS_READS_AT_ONCE: usize = 4;
pub const RUNNING_REFRESH: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatusRead {
    #[default]
    Unread,
    Queued,
    Loading,
    Settled,
    Due,
}

#[derive(Default)]
struct Slots {
    reading: usize,
    waiting: VecDeque<WeakEntity<GithubPreview>>,
}

#[derive(Clone, Default)]
pub struct StatusReads(Rc<RefCell<Slots>>);

impl StatusReads {
    #[cfg(feature = "testing")]
    pub fn reading(&self) -> usize {
        self.0.borrow().reading
    }

    fn pump(&self, cx: &mut App) {
        loop {
            let next = {
                let mut slots = self.0.borrow_mut();
                if slots.reading >= STATUS_READS_AT_ONCE {
                    return;
                }
                let Some(next) = slots.waiting.pop_front() else {
                    return;
                };
                slots.reading += 1;
                next
            };
            let started = next
                .update(cx, |preview, cx| preview.start_status(cx))
                .unwrap_or(false);
            if !started {
                self.0.borrow_mut().reading -= 1;
            }
        }
    }

    fn finish(&self, cx: &mut App) {
        self.0.borrow_mut().reading -= 1;
        self.pump(cx);
    }
}

pub fn request_status(preview: &Entity<GithubPreview>, cx: &mut App) {
    if let Some(reads) = preview.update(cx, |preview, cx| preview.queue_status(cx)) {
        reads.pump(cx);
    }
}

impl GithubPreview {
    pub fn link_status(&self) -> Option<LinkStatus> {
        self.status
    }

    pub fn wants_status(&self) -> bool {
        matches!(self.status_read, StatusRead::Unread | StatusRead::Due)
    }

    fn queue_status(&mut self, cx: &mut Context<Self>) -> Option<StatusReads> {
        if !self.wants_status() {
            return None;
        }
        self.status_read = StatusRead::Queued;
        let reads = self.reads.clone();
        reads.0.borrow_mut().waiting.push_back(cx.weak_entity());
        Some(reads)
    }

    fn start_status(&mut self, cx: &mut Context<Self>) -> bool {
        if self.status_read != StatusRead::Queued {
            return false;
        }
        self.status_read = StatusRead::Loading;
        let pr = self.linked.kind == WorkItemKind::Pr;
        let item = self.request::<InboxItemGet>(
            InboxItemParams {
                provider: ForgeId::new("github"),
                item: ItemRef {
                    cwd: Some(self.cwd.clone()),
                    repo: Some(self.linked.repo.clone()),
                    kind: Some(if pr { InboxKind::Pr } else { InboxKind::Issue }),
                    number: Some(self.linked.number),
                },
                force: None,
            },
            cx,
        );
        let checks = GithubPrChecksParams {
            cwd: self.cwd.clone(),
            repo: self.linked.repo.clone(),
            number: self.linked.number,
        };
        let reads = self.reads.clone();
        cx.spawn(async move |preview, cx| {
            let item = item.await.ok();
            let checks = match &item {
                Some(item) if pr && item.state == "open" => {
                    match preview.update(cx, |preview, cx| {
                        preview.request::<InboxGithubPrChecks>(checks, cx)
                    }) {
                        Ok(request) => request.await.ok(),
                        Err(_) => None,
                    }
                }
                _ => None,
            };
            let read = item.map(|item| work_item_status(pr, &item, checks.as_ref()));
            let _ = preview.update(cx, |preview, cx| preview.settle_status(read, cx));
            cx.update(|cx| reads.finish(cx));
        })
        .detach();
        cx.notify();
        true
    }

    pub(super) fn settle_status(
        &mut self,
        read: Option<Option<LinkStatus>>,
        cx: &mut Context<Self>,
    ) {
        if let Some(status) = read {
            self.status = status;
        }
        self.status_read = StatusRead::Settled;
        let running = self
            .status
            .is_some_and(|status| status.tone == LinkTone::Running);
        self._refresh = running.then(|| {
            cx.spawn(async move |preview, cx| {
                cx.background_executor().timer(RUNNING_REFRESH).await;
                let _ = preview.update(cx, |preview, cx| {
                    preview.status_read = StatusRead::Due;
                    cx.notify();
                });
            })
        });
        cx.notify();
    }
}

pub fn work_item_status(
    pr: bool,
    item: &InboxItem,
    checks: Option<&GithubChecks>,
) -> Option<LinkStatus> {
    let tone = match (pr, item.state.as_str()) {
        (true, "merged") => LinkTone::Merged,
        (true, "closed") => LinkTone::Closed,
        (true, "open") => checks.and_then(checks_tone).unwrap_or(if item.draft {
            LinkTone::Draft
        } else {
            LinkTone::Open
        }),
        (false, "open") => LinkTone::Open,
        (false, "closed") if item.state_reason.as_deref() == Some("not_planned") => LinkTone::Draft,
        (false, "closed") => LinkTone::Merged,
        _ => return None,
    };
    Some(LinkStatus { tone })
}

fn checks_tone(checks: &GithubChecks) -> Option<LinkTone> {
    let any = |state| checks.checks.iter().any(|check| check.state == state);
    if any(CheckState::Pending) {
        Some(LinkTone::Running)
    } else if any(CheckState::Fail) {
        Some(LinkTone::Failed)
    } else {
        None
    }
}

#[derive(Default)]
pub struct ReplyLinks {
    previews: RefCell<HashMap<String, Entity<GithubPreview>>>,
    source: Option<Source>,
}

struct Source {
    machine: (Entity<Machines>, MachineId),
    cwd: String,
    owner: gpui::EntityId,
    reads: StatusReads,
}

impl ReplyLinks {
    pub fn live(
        machine: (Entity<Machines>, MachineId),
        cwd: String,
        owner: gpui::EntityId,
    ) -> Self {
        Self {
            previews: RefCell::default(),
            source: Some(Source {
                machine,
                cwd,
                owner,
                reads: StatusReads::default(),
            }),
        }
    }

    pub fn insert(&self, url: String, preview: Entity<GithubPreview>) {
        self.previews.borrow_mut().insert(url, preview);
    }

    fn preview(&self, target: &str) -> Option<Entity<GithubPreview>> {
        self.previews.borrow().get(target).cloned()
    }

    fn live_preview(&self, target: &str, cx: &mut App) -> Option<Entity<GithubPreview>> {
        use gpui::AppContext as _;
        let source = self.source.as_ref()?;
        let item = minicode_display::github::parse_github_work_item_url(target)?;
        let key = item.url.to_ascii_lowercase();
        if let Some(preview) = self.preview(&key) {
            return Some(preview);
        }
        let preview = cx.new(|cx| {
            GithubPreview::new(
                item,
                source.cwd.clone(),
                source.machine.clone(),
                source.reads.clone(),
                cx,
            )
        });
        let owner = source.owner;
        cx.observe(&preview, move |_, cx| cx.notify(owner)).detach();
        self.insert(key, preview.clone());
        Some(preview)
    }
}

impl LinkReferences for ReplyLinks {
    fn forge(&self, target: &str) -> Option<SharedString> {
        minicode_display::github::parse_github_work_item_url(target).map(|_| "github".into())
    }

    fn status(&self, target: &str, cx: &App) -> Option<LinkStatus> {
        let preview = if self.source.is_some() {
            let item = minicode_display::github::parse_github_work_item_url(target)?;
            self.preview(&item.url.to_ascii_lowercase())
        } else {
            self.preview(target)
        };
        preview?.read(cx).link_status()
    }

    fn seen(&self, target: &str, _: &mut Window, cx: &mut App) {
        if let Some(preview) = self
            .preview(target)
            .or_else(|| self.live_preview(target, cx))
            && preview.read(cx).wants_status()
        {
            cx.defer(move |cx| request_status(&preview, cx));
        }
    }
}
