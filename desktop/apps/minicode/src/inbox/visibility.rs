use super::*;

pub trait InboxVisibilityHost: 'static {
    fn inbox_shown(&self, id: gpui::EntityId) -> bool;
}

impl Inbox {
    pub fn bind_visibility<H: InboxVisibilityHost>(
        &mut self,
        host: &Entity<H>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = cx.entity_id();
        let changed = cx.observe_in(host, window, move |inbox, host, window, cx| {
            let visible =
                host.read(cx).inbox_shown(id) && window.is_window_active() && window.is_visible();
            inbox.set_checks_polling(visible, cx);
        });
        let weak = host.downgrade();
        let activation = cx.observe_window_activation(window, move |inbox, window, cx| {
            let visible = weak
                .upgrade()
                .is_some_and(|host| host.read(cx).inbox_shown(id))
                && window.is_window_active()
                && window.is_visible();
            inbox.set_checks_polling(visible, cx);
        });
        let weak = host.downgrade();
        let visibility = cx.observe_window_visibility(window, move |inbox, _, window, cx| {
            let visible = weak
                .upgrade()
                .is_some_and(|host| host.read(cx).inbox_shown(id))
                && window.is_window_active()
                && window.is_visible();
            inbox.set_checks_polling(visible, cx);
        });
        self._subscriptions
            .extend([changed, activation, visibility]);
    }

    pub fn set_checks_polling(&mut self, polling: bool, cx: &mut Context<Self>) {
        self.polling = polling;
        if let Some(checks) = self
            .detail()
            .and_then(|detail| detail.read(cx).pr()?.checks.clone())
        {
            checks.update(cx, |checks, cx| checks.set_polling(polling, cx));
        }
    }
}
