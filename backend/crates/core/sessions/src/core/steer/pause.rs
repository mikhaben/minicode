use super::*;

impl Steers {
    pub(in crate::core) fn forget_unsent_reports(&mut self, ids: &HashSet<String>) {
        let keep = |pending: &Pending| !ids.contains(&pending.request.message.id);
        self.waiting.retain(keep);
        self.preparing.take_if(|pending| !keep(pending));
    }
}
