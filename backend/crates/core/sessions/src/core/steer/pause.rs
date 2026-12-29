use super::*;

impl SessionCore {
    pub(super) async fn return_held_steer(&mut self, id: &str, pending: &Pending) -> bool {
        self.tree_paused(id)
            && pending.is_report()
            && self.load(id).await.is_ok()
            && self.defer_report_input(id, &pending.request.message).await
    }
}

impl Steers {
    pub(in crate::core) fn forget_unsent_reports(&mut self, ids: &HashSet<String>) {
        let keep = |pending: &Pending| !ids.contains(&pending.request.message.id);
        self.waiting.retain(keep);
        self.refused.retain(keep);
        self.preparing.take_if(|pending| !keep(pending));
    }
}
