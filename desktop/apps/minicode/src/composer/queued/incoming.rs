use super::*;

impl Composer {
    pub(crate) fn pending_queue_status(&self, id: &str, cx: &App) -> (bool, Option<String>) {
        self.backend_queue
            .queue
            .as_ref()
            .map(|queue| {
                let queue = queue.read(cx);
                (queue.pending.contains(id), queue.failures.get(id).cloned())
            })
            .unwrap_or_default()
    }

    pub(crate) fn discard_pending_queue(
        &mut self,
        id: &str,
        window: gpui::AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        if let Some(queue) = self.backend_queue.queue.clone() {
            queue.update(cx, |queue, cx| {
                let action = queue
                    .uncertain
                    .get(id)
                    .map(|(action, _)| action.clone())
                    .unwrap_or_else(|| commands::Action::Remove(id.into()));
                queue.act(action, window, cx);
            });
        }
    }
}
