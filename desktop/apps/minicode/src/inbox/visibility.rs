use super::*;
use crate::workspace::Workspace;

impl Inbox {
    pub(crate) fn bind_visibility(
        &mut self,
        workspace: &Entity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = cx.entity_id();
        let changed = cx.observe_in(workspace, window, move |inbox, workspace, window, cx| {
            let visible = workspace.read(cx).inbox_shown(id)
                && window.is_window_active()
                && window.is_visible();
            inbox.set_checks_polling(visible, cx);
        });
        let weak = workspace.downgrade();
        let activation = cx.observe_window_activation(window, move |inbox, window, cx| {
            let visible = weak
                .upgrade()
                .is_some_and(|workspace| workspace.read(cx).inbox_shown(id))
                && window.is_window_active()
                && window.is_visible();
            inbox.set_checks_polling(visible, cx);
        });
        let weak = workspace.downgrade();
        let visibility = cx.observe_window_visibility(window, move |inbox, _, window, cx| {
            let visible = weak
                .upgrade()
                .is_some_and(|workspace| workspace.read(cx).inbox_shown(id))
                && window.is_window_active()
                && window.is_visible();
            inbox.set_checks_polling(visible, cx);
        });
        self._subscriptions
            .extend([changed, activation, visibility]);
    }

    pub(crate) fn set_checks_polling(&mut self, polling: bool, cx: &mut Context<Self>) {
        self.polling = polling;
        if let Some(checks) = self
            .detail()
            .and_then(|detail| detail.read(cx).pr()?.checks.clone())
        {
            checks.update(cx, |checks, cx| checks.set_polling(polling, cx));
        }
    }
}
