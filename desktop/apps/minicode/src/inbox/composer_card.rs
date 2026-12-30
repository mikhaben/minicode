use super::*;
use minicode_app_client::rules::inbox_start::{InboxCard, compose_message};
use minicode_connection::minicode_protocol::sessions::SessionPresentation;

use minicode_inbox::mini_card::mini_card;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InboxDraft {
    pub card: Option<InboxCard>,
    pub presentation: SessionPresentation,
}

impl Composer {
    pub fn inbox_draft(&self) -> Option<&InboxDraft> {
        self.inbox.as_ref()
    }

    pub fn set_inbox_draft(&mut self, draft: Option<InboxDraft>, cx: &mut Context<Self>) {
        self.inbox = draft;
        cx.notify();
    }

    pub(super) fn has_inbox_card(&self) -> bool {
        self.inbox
            .as_ref()
            .is_some_and(|draft| draft.card.is_some())
    }

    pub(super) fn with_inbox_card(&self, text: &str) -> String {
        match self.inbox.as_ref().and_then(|draft| draft.card.as_ref()) {
            Some(card) => compose_message(Some(card), text),
            None => text.to_owned(),
        }
    }

    pub fn session_presentation(&self) -> Option<SessionPresentation> {
        match &self.inbox {
            Some(draft) => Some(draft.presentation.clone()),
            None => self.note_session_presentation(),
        }
    }

    fn drop_inbox_card(&mut self, cx: &mut Context<Self>) {
        if let Some(draft) = &mut self.inbox {
            draft.card = None;
            cx.notify();
        }
    }

    pub(super) fn render_inbox_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let card = self.inbox.as_ref()?.card.as_ref()?;
        let theme = *theme(cx);
        let composer = cx.entity().downgrade();
        Some(mini_card(
            card,
            &theme,
            Some(move |_: &mut Window, cx: &mut App| {
                let _ = composer.update(cx, |composer, cx| composer.drop_inbox_card(cx));
            }),
        ))
    }
}
