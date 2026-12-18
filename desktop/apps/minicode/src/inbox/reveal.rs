use gpui::{Context, Task};
use minicode_app_client::rules::inbox::{InboxSource, item_key};
use minicode_app_client::rules::inbox_start::{linked_item_key, matches_linked};
use minicode_connection::minicode_protocol::ForgeId;
use minicode_connection::minicode_protocol::inbox::{
    self, InboxItem, InboxItemGet, InboxItemParams, ItemRef,
};
use minicode_connection::minicode_protocol::sessions::{LinkedWorkItem, WorkItemKind};

use super::Inbox;

const GITHUB: &str = "github";

#[derive(Default)]
pub(super) struct Reveal {
    target: Option<LinkedWorkItem>,
    item: Option<InboxItem>,
    _fetch: Option<Task<()>>,
}

impl Reveal {
    pub(super) fn shown(
        &self,
        source: InboxSource,
        listed: &[InboxItem],
        visible: Vec<InboxItem>,
    ) -> Vec<InboxItem> {
        let Some(target) = self
            .target
            .as_ref()
            .filter(|_| source == InboxSource::Github)
        else {
            return visible;
        };
        let targeted = listed
            .iter()
            .find(|item| matches_linked(item, target))
            .or_else(|| {
                self.item
                    .as_ref()
                    .filter(|item| matches_linked(item, target))
            });
        match targeted {
            Some(targeted)
                if !visible
                    .iter()
                    .any(|item| item_key(item) == item_key(targeted)) =>
            {
                std::iter::once(targeted.clone()).chain(visible).collect()
            }
            _ => visible,
        }
    }
}

impl Inbox {
    pub fn reveal(&mut self, target: LinkedWorkItem, cx: &mut Context<Self>) {
        self.source = InboxSource::Github;
        self.list = super::list::card_list();
        self.search.update(cx, |search, cx| search.set_text("", cx));
        self.selected = Some(linked_item_key(&target));
        let listed = self
            .listed()
            .iter()
            .any(|item| matches_linked(item, &target));
        let fetch = (!listed).then(|| self.fetch_target(&target, cx));
        self.reveal = Reveal {
            target: Some(target),
            item: None,
            _fetch: fetch,
        };
        cx.notify();
    }

    fn fetch_target(&self, target: &LinkedWorkItem, cx: &mut Context<Self>) -> Task<()> {
        let request = self.state.read(cx).machine().request::<InboxItemGet>(
            InboxItemParams {
                provider: ForgeId::new(GITHUB),
                item: ItemRef {
                    cwd: Some(self.cwd.clone()),
                    repo: Some(target.repo.clone()),
                    kind: Some(match target.kind {
                        WorkItemKind::Pr => inbox::WorkItemKind::Pr,
                        _ => inbox::WorkItemKind::Issue,
                    }),
                    number: Some(target.number),
                },
                force: None,
            },
            cx,
        );
        cx.spawn(async move |inbox, cx| {
            let Ok(item) = request.await else {
                return;
            };
            let _ = inbox.update(cx, |inbox, cx| {
                inbox.reveal.item = Some(InboxItem {
                    project_path: inbox.cwd.clone(),
                    provider: ForgeId::new(GITHUB),
                    ..item
                });
                cx.notify();
            });
        })
    }
}
