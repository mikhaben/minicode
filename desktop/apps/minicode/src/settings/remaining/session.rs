use super::SessionView;
use crate::settings::remaining::local::Local;
use gpui::App;

impl SessionView {
    pub(super) fn sync_user_preferences(&mut self, cx: &App) {
        if let Some(prefs) = cx.try_global::<Local>() {
            self.undo_send = prefs.undo_send;
            self.follow_up = if prefs.follow_up == "queue" {
                minicode_connection::minicode_protocol::settings::FollowUpBehavior::Queue
            } else {
                minicode_connection::minicode_protocol::settings::FollowUpBehavior::Steer
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};
    #[gpui::test]
    fn changing_sending_preferences_reaches_a_session_without_reopening_it(
        cx: &mut TestAppContext,
    ) {
        let root = tempfile::tempdir().expect("isolated preferences");
        cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
        let runtime = minicode_connection::runtime().expect("synthetic runtime");
        let machines = cx.new(|_| {
            minicode_connection::machines::Machines::new(
                runtime.handle().clone(),
                crate::app::client_options(),
            )
        });
        let machine = crate::machine::Machine {
            machines,
            id: minicode_connection::machines::MachineId::local(),
        };
        let composer =
            cx.new(|cx| crate::composer::Composer::new(None, false, machine.clone(), cx));
        let view = cx.new(|cx| {
            SessionView::new(
                crate::drafts::DraftKey {
                    environment_id: "local".into(),
                    session_id: "one".into(),
                },
                "one".into(),
                composer,
                machine,
                std::rc::Rc::new(crate::listing::Clock::system()),
                cx,
            )
        });
        cx.update(|cx| {
            let mut prefs = cx.global::<Local>().clone();
            prefs.undo_send = false;
            prefs.follow_up = "queue".into();
            cx.set_global(prefs);
        });
        view.update(cx, |view, cx| {
            view.send("synthetic prompt".into(), false, Vec::new(), cx);
            assert!(!view.undo_send);
            assert_eq!(
                view.follow_up,
                minicode_connection::minicode_protocol::settings::FollowUpBehavior::Queue
            );
        });
    }
}
