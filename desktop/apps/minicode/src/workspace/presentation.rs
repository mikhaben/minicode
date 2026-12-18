use minicode_connection::minicode_protocol::presentation::{
    PresentationIntent, PresentationIntents, PresentationIntentsParams, SessionPlacement,
};

use super::*;

impl Workspace {
    pub(super) fn follow_presentation(
        &self,
        machine: &Machine,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let subscribed =
            machine.subscribe::<PresentationIntents>(PresentationIntentsParams::default(), cx);
        cx.spawn(async move |workspace, cx| {
            let Ok(mut subscription) = subscribed else {
                return;
            };
            while let Some(step) = subscription.next().await {
                let Ok(Step::Event { data, .. }) = step else {
                    continue;
                };
                let live = cx.update(|cx| {
                    let Some(workspace) = workspace.upgrade() else {
                        return false;
                    };
                    let current = crate::window::current(cx).map(|(_, current)| current);
                    if current.is_none_or(|current| current == workspace)
                        && let Some(window) = crate::window::window_of(&workspace, cx)
                    {
                        let _closed = window.update(cx, |_, window, cx| {
                            workspace.update(cx, |workspace, cx| {
                                workspace.presentation_intent(&data, window, cx)
                            })
                        });
                    }
                    true
                });
                if !live {
                    return;
                }
            }
        })
    }

    pub(crate) fn presentation_intent(
        &mut self,
        intent: &PresentationIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match intent {
            PresentationIntent::FocusSession(params) => {
                let parent = self
                    .sessions
                    .rows()
                    .find(|row| row.id == params.session_id)
                    .and_then(|row| row.parent_session_id.clone());
                let shown = parent.as_deref().unwrap_or(&params.session_id);
                if let Some(tab) = self.decks.session_tab(shown).map(|tab| tab.id.clone()) {
                    self.decks.select(&tab);
                    self.show_active(window, cx);
                }
            }
            PresentationIntent::CloseSession(params) => {
                if let Some(tab) = self
                    .decks
                    .session_tab(&params.session_id)
                    .map(|tab| tab.id.clone())
                {
                    self.close_tab(&tab, window, cx);
                }
            }
            PresentationIntent::OpenSession(params)
                if params.placement != Some(SessionPlacement::Background) =>
            {
                self.reveal_listed(params.session_id.clone(), false, window, cx);
            }
            PresentationIntent::OpenSession(_) | PresentationIntent::Unknown => {}
        }
    }
}
