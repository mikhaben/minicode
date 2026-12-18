use gpui::PromptLevel;
use minicode_app_client::rules::catalog::HARNESSES;
use minicode_connection::model_catalogs::ModelCatalogs;

use super::*;

impl BranchPicker {
    pub(super) fn generate_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.generating.is_some() {
            self.cancel_generation(cx);
            self.focus_message(window, cx);
            cx.notify();
            return;
        }
        let Some(blocked) = self
            .blocked
            .as_ref()
            .filter(|blocked| blocked.busy.is_none())
        else {
            return;
        };
        blocked
            .message
            .update(cx, |field, cx| field.set_disabled(true, cx));
        let catalogs = ModelCatalogs::shared(cx);
        let harness = catalogs
            .read(cx)
            .state(&self.machine.id, None)
            .and_then(|state| {
                HARNESSES
                    .iter()
                    .find(|harness| !state.models(harness).is_empty())
            })
            .copied()
            .unwrap_or(HARNESSES[0]);
        let (machine, cwd) = (self.machine.clone(), self.cwd.clone());
        let ticket = Rc::new(TextRunTicket::default());
        let running = ticket.clone();
        let task = cx.spawn_in(window, async move |picker, cx| {
            let generated = crate::source_control::commit_message::generate(
                machine,
                harness,
                cwd,
                running.clone(),
                cx,
            )
            .await;
            let _ = picker.update_in(cx, |picker, window, cx| {
                if !picker
                    .generating
                    .as_ref()
                    .is_some_and(|(_, ticket)| Rc::ptr_eq(ticket, &running))
                {
                    return;
                }
                picker.generating = None;
                if let Some(blocked) = &picker.blocked {
                    blocked.message.update(cx, |field, cx| {
                        field.set_disabled(false, cx);
                        if let Ok(message) = &generated {
                            field.set_text(message.clone(), cx);
                        }
                    });
                }
                if let Err(error) = generated {
                    drop(window.prompt(PromptLevel::Critical, &error, None, &["OK"], cx));
                }
                picker.focus_message(window, cx);
                cx.notify();
            });
        });
        self.generating = Some((task, ticket));
        cx.notify();
    }

    fn focus_message(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(blocked) = &self.blocked {
            window.focus(&blocked.message.focus_handle(cx), cx);
        }
    }

    pub(super) fn cancel_generation(&mut self, cx: &mut App) {
        let Some((task, ticket)) = self.generating.take() else {
            return;
        };
        ticket.cancel(&self.machine, cx);
        if !ticket.admitted() {
            task.detach();
        }
        if let Some(blocked) = &self.blocked {
            blocked
                .message
                .update(cx, |field, cx| field.set_disabled(false, cx));
        }
    }
}
