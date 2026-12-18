use super::*;
use minicode_app_client::rules::follow_up::SentPlace;
use minicode_connection::minicode_protocol::sessions::SendingMessage;
use minicode_ui::draft_files::attachment_key;

#[derive(Default)]
pub(super) struct ComposerDelivery {
    drafts: HashMap<String, Draft>,
    taking_back: HashSet<String>,
}

impl ComposerDelivery {
    pub(super) fn drain_drafts(&mut self) -> Vec<Draft> {
        self.drafts.drain().map(|(_, draft)| draft).collect()
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct SendingRow {
    pub id: String,
    pub text: String,
    pub attachments: Vec<Attachment>,
    pub place: SentPlace,
}

impl Composer {
    pub(crate) fn recall(
        &mut self,
        text: &str,
        attachments: Vec<Attachment>,
        cx: &mut Context<Self>,
    ) {
        if self.recall_waits_for_queue_edit(text, &attachments, cx) {
            return;
        }
        let files = attachments
            .into_iter()
            .map(DraftFile::from_attachment)
            .collect();
        self.replace_files(files, cx);
        self.hydrate_recalled_photos(cx);
        self.set_text(text, cx);
        self.set_editing(true, cx);
    }

    pub(super) fn recall_on_up(&mut self, cx: &mut Context<Self>) -> bool {
        let at_start = self.field.read(cx).selection().range == (0..0);
        if !at_start || !self.is_empty(cx) || self.send_state_session().is_none() {
            return false;
        }
        cx.emit(ComposerEvent::RecallLastTurn);
        true
    }

    pub(crate) fn prune_delivery(&mut self, retained: &HashSet<String>, cx: &mut App) {
        let drop_ids: Vec<String> = self
            .delivery
            .drafts
            .keys()
            .filter(|id| !retained.contains(*id) && !self.delivery.taking_back.contains(*id))
            .cloned()
            .collect();
        for id in drop_ids {
            if let Some(draft) = self.delivery.drafts.remove(&id) {
                attachment_image::release_draft(draft, cx);
            }
        }
        if self.sending_empty()
            && self.delivery.drafts.is_empty()
            && self.delivery.taking_back.is_empty()
        {
            for (_, photo) in self.sent_photos.drain() {
                photo.release_from_atlas(cx);
            }
        }
    }

    pub(super) fn delivery_taking_back(&mut self, id: &str) -> bool {
        self.delivery.taking_back.insert(id.to_owned())
    }

    pub(super) fn delivery_taken_back(&mut self, id: &str, accepted: bool, cx: &mut App) {
        self.delivery.taking_back.remove(id);
        if accepted && let Some(draft) = self.delivery.drafts.remove(id) {
            attachment_image::release_draft(draft, cx);
        }
    }

    pub(crate) fn remember_delivery(
        &mut self,
        id: String,
        draft: Option<Draft>,
        cx: &mut Context<Self>,
    ) {
        if let Some(draft) = draft
            && let Some(previous) = self.delivery.drafts.insert(id.clone(), draft)
        {
            attachment_image::release_draft(previous, cx);
        }
        self.sent(id, cx);
    }

    pub(super) fn restore_delivery(
        &mut self,
        message: &SendingMessage,
        cx: &mut Context<Self>,
    ) -> bool {
        self.restore_delivery_snapshot(&message.id, &message.attachments, cx)
    }

    pub(crate) fn restore_refused_delivery(
        &mut self,
        id: Option<&str>,
        text: &str,
        attachments: &[Attachment],
        cx: &mut Context<Self>,
    ) {
        if let Some(draft) = id.and_then(|id| self.delivery.drafts.remove(id)) {
            self.restore_draft(draft, cx);
            return;
        }
        let files = self.restored_attachment_refs(attachments, &[]);
        self.replace_files(files, cx);
        self.hydrate_recalled_photos(cx);
        self.set_text(text, cx);
        cx.notify();
    }

    fn restore_delivery_snapshot(
        &mut self,
        id: &str,
        attachments: &[Attachment],
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(draft) = self.delivery.drafts.remove(id) else {
            return false;
        };
        self.restore_snapshot(draft, attachments, cx);
        true
    }

    pub(crate) fn restore_snapshot(
        &mut self,
        mut draft: Draft,
        attachments: &[Attachment],
        cx: &mut Context<Self>,
    ) {
        draft.files = self.restored_attachment_refs(attachments, &draft.files);
        self.restore_draft(draft, cx);
    }

    pub(crate) fn restore_draft(&mut self, draft: Draft, cx: &mut Context<Self>) {
        self.editing = draft.editing;
        self.workspace_preparation = draft.workspace_preparation;
        let (text, decoded) =
            minicode_app_client::rules::automation_mentions::composer_text(&draft.text);
        let mut picks = draft.automations;
        picks.extend(decoded);
        self.menus.update(cx, |menus, _| {
            menus.restore_mcp_tags(draft.mcp_tags);
            menus.restore_automation_picks(picks);
            menus.restore_folder_placed(draft.folder_placed);
        });
        self.highlighted = None;
        self.replace_files(draft.files, cx);
        self.hydrate_recalled_photos(cx);
        self.field.update(cx, |field, cx| {
            field.set_text(text, cx);
            field.select(draft.selection, cx);
        });
        cx.notify();
    }

    pub(super) fn restored_attachment_refs(
        &mut self,
        attachments: &[Attachment],
        kept: &[DraftFile],
    ) -> Vec<DraftFile> {
        attachments
            .iter()
            .map(|attachment| {
                let key = attachment_key(attachment);
                let photo = key
                    .as_ref()
                    .and_then(|key| {
                        kept.iter().find_map(|file| {
                            let original = file
                                .backend_attachment()
                                .cloned()
                                .or_else(|| file.by_path());
                            (original.as_ref().and_then(attachment_key).as_ref() == Some(key))
                                .then(|| file.photo.clone())
                                .flatten()
                        })
                    })
                    .or_else(|| key.and_then(|key| self.sent_photos.remove(&key)));
                let mut file = DraftFile::from_attachment(attachment.clone());
                file.photo = photo;
                file
            })
            .collect()
    }
}
