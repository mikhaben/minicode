use super::*;

#[derive(Clone, Copy)]
pub enum InboxTarget {
    Notifications,
    Github,
    Gitlab,
}

impl SettingsView {
    pub fn select_inbox(&mut self, target: InboxTarget, cx: &mut Context<Self>) {
        let setting = match target {
            InboxTarget::Notifications => "project-notifications",
            InboxTarget::Github => "github",
            InboxTarget::Gitlab => "gitlab",
        };
        self.go(
            crate::settings::search::Result {
                page: "inbox",
                label: "Inbox",
                setting: Some(setting),
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};

    #[gpui::test]
    fn inbox_links_reveal_notifications_and_the_requested_provider(cx: &mut TestAppContext) {
        let fixture = crate::settings::flow_tests::Fixture::new(cx);
        let runtime = cx.read(|cx| {
            cx.global::<crate::settings::runtime::SettingsRuntime>()
                .clone()
        });
        let view = cx.new(|cx| {
            SettingsView::new(
                vec![SettingsTarget {
                    name: "Synthetic machine".into(),
                    machine: fixture.machine.clone(),
                }],
                runtime.store,
                runtime.shortcuts,
                cx,
            )
        });
        for (target, expected) in [
            (InboxTarget::Notifications, "project-notifications"),
            (InboxTarget::Github, "github"),
            (InboxTarget::Gitlab, "gitlab"),
        ] {
            view.update(cx, |view, cx| {
                view.select_inbox(target, cx);
                assert_eq!(view.page.as_ref(), "inbox");
                assert_eq!(view.reveal.selected.get(), Some(expected));
                assert!(view.pending_scroll);
            });
        }
    }
}
