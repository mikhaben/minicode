use super::*;
use minicode_connection::minicode_protocol::sessions::{SessionCancelParams, SessionsCancel};

impl SessionView {
    pub(in crate::session_view) fn unconfirmed_busy(&self) -> bool {
        self.delivery.pending.iter().any(|(local, pending)| {
            !pending.held
                && (pending.revision.is_some()
                    || self.outgoing.iter().any(|entry| {
                        entry.local == *local && matches!(entry.delivery, Delivery::Sending)
                    }))
        })
    }

    pub(in crate::session_view) fn stop_or_defer(&mut self, cx: &mut Context<Self>) {
        if !self.has_cancel_target(cx) {
            return;
        }
        let running = self.live.value().and_then(|host| {
            (host.status == SessionStatus::Running)
                .then_some(host.run_id.clone())
                .flatten()
        });
        if running.is_none() && self.unconfirmed_busy() {
            self.delivery.deferred_stop = true;
            return;
        }
        self.cancel_delivery_run(running, cx);
    }

    pub(super) fn settle_deferred_stop(&mut self, cx: &mut Context<Self>) {
        if !self.delivery.deferred_stop {
            return;
        }
        if let Some(run_id) = self.live.value().and_then(|host| {
            (host.status == SessionStatus::Running)
                .then_some(host.run_id.clone())
                .flatten()
        }) {
            self.delivery.deferred_stop = false;
            self.cancel_delivery_run(Some(run_id), cx);
        } else if !self.unconfirmed_busy() {
            self.delivery.deferred_stop = false;
        }
    }

    pub(in crate::session_view) fn cancel_delivery_run(
        &mut self,
        run_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let request = self.machine.request::<SessionsCancel>(
            SessionCancelParams {
                session_id: self.key.session_id.clone(),
                run_id,
                agents: None,
                app: None,
            },
            cx,
        );
        cx.spawn(async move |view, cx| {
            if let Err(error) = request.await {
                let _ = view.update(cx, |view, cx| {
                    view.problem(format!("Stopping failed: {error}"), cx)
                });
            }
        })
        .detach();
    }
}
