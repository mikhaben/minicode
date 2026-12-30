use std::collections::BTreeMap;

use gpui::{AppContext, Context, Entity, Subscription, Window};
use minicode_app_client::rules::labels::session_display_title;
use minicode_connection::minicode_protocol::sessions::{
    LinkedWorkItem, SessionUpdateParams, SessionsUpdate,
};
use minicode_ui::MenuItem;

use super::Workspace;
use minicode_inbox::link_dialog::{LinkDialog, LinkDialogEvent, menu_label};

pub struct LinkDialogSurface {
    dialog: Entity<LinkDialog>,
    _events: Subscription,
}

impl Workspace {
    pub fn link_dialog(&self) -> Option<&Entity<LinkDialog>> {
        self.link_dialog.as_ref().map(|surface| &surface.dialog)
    }

    pub(super) fn link_menu_item(&self, session_id: &str, cx: &mut Context<Self>) -> MenuItem {
        let linked = self
            .summary_of(session_id)
            .is_some_and(|row| row.linked_work_item.is_some());
        let workspace = cx.entity().downgrade();
        let id = session_id.to_owned();
        MenuItem::new(menu_label(linked), move |window, cx| {
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.close_session_menu(cx);
                workspace.open_link_dialog(&id, window, cx);
            });
        })
        .icon(minicode_ui::HugeIcon::Link)
    }

    pub fn open_link_dialog(
        &mut self,
        session_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.summary_of(session_id) else {
            return;
        };
        let title = session_display_title(&row.title, &row.harness).to_owned();
        let id = session_id.to_owned();
        let dialog =
            cx.new(|cx| LinkDialog::new(id, title, row.linked_work_item.clone(), window, cx));
        let events = cx.subscribe(&dialog, |workspace, dialog, event: &LinkDialogEvent, cx| {
            let id = dialog.read(cx).session_id().to_owned();
            workspace.link_dialog = None;
            if let LinkDialogEvent::Save(item) = event {
                workspace.set_linked_work_item(&id, item.clone(), cx);
            }
            cx.notify();
        });
        self.link_dialog = Some(LinkDialogSurface {
            dialog,
            _events: events,
        });
        cx.notify();
    }

    pub fn set_linked_work_item(
        &mut self,
        session_id: &str,
        item: Option<LinkedWorkItem>,
        cx: &mut Context<Self>,
    ) {
        let Some((machine, project_id, raw)) = self.target_of(session_id) else {
            return;
        };
        self.close_linked_panel(session_id, cx);
        let request = machine.request::<SessionsUpdate>(
            SessionUpdateParams {
                project_id,
                session_id: raw,
                title: None,
                archived: None,
                stop_working: None,
                linked_work_item: Some(item),
                fallback_models: None,
                attributes: BTreeMap::new(),
                expected_revision: None,
                app: None,
            },
            cx,
        );
        cx.spawn(async move |workspace, cx| {
            let Err(error) = request.await else {
                return;
            };
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.report(format!("Could not update the GitHub link. {error}"));
                cx.notify();
            });
        })
        .detach();
    }
}
