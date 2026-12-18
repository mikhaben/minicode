use std::path::Path;
use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use super::forge::Forge;
use minicode_protocol::ForgeId;
use minicode_protocol::automations::AutomationTriggerKind;
use minicode_protocol::sessions::LinkedWorkItem;
use minicode_sessions::ports::LinkedItemCheck;
use minicode_transcript::session_title::WorkItemHint;

#[derive(Clone)]
pub struct Forges {
    inner: Arc<Inner>,
}

struct Inner {
    forges: Vec<Arc<dyn Forge>>,
    stop: CancellationToken,
}

impl Forges {
    pub fn new(forges: Vec<Arc<dyn Forge>>, stop: CancellationToken) -> Forges {
        Forges {
            inner: Arc::new(Inner { forges, stop }),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &dyn Forge> {
        self.inner.forges.iter().map(|forge| forge.as_ref())
    }

    pub fn get(&self, id: ForgeId) -> Option<&dyn Forge> {
        self.iter().find(|forge| forge.descriptor().id == id)
    }

    pub fn shared(&self, id: ForgeId) -> Option<Arc<dyn Forge>> {
        self.inner
            .forges
            .iter()
            .find(|forge| forge.descriptor().id == id)
            .cloned()
    }

    pub fn label(&self, id: ForgeId) -> &'static str {
        self.get(id)
            .map_or("This provider", |forge| forge.descriptor().label)
    }

    pub fn trigger_kind(&self, id: ForgeId) -> AutomationTriggerKind {
        self.get(id)
            .map_or(AutomationTriggerKind::Unknown, |forge| {
                forge.descriptor().events.trigger
            })
    }

    pub fn linking(&self) -> Option<&dyn Forge> {
        self.iter().find(|forge| forge.links().is_some())
    }

    pub async fn link(
        &self,
        message: &str,
        cwd: &Path,
        hint: Option<WorkItemHint>,
    ) -> Option<LinkedWorkItem> {
        let links = self.linking()?.links()?;
        links.link(message, cwd, hint).await
    }

    pub fn code_host(&self) -> Option<&dyn Forge> {
        self.iter().find(|forge| forge.code_host().is_some())
    }

    pub fn stop(&self) {
        self.inner.stop.cancel();
    }
}

impl LinkedItemCheck for Forges {
    fn parse(&self, url: &str) -> Option<LinkedWorkItem> {
        self.iter()
            .find_map(|forge| forge.links())
            .and_then(|links| links.parse_url(url))
    }
}
