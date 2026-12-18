use minicode_connection::minicode_protocol::context::HistoryClaudeShellCommands;

use super::*;

#[cfg(test)]
#[path = "shell_history_tests.rs"]
mod tests;

impl SessionView {
    pub(super) fn read_shell_history(&mut self, cx: &mut Context<Self>) {
        let Some(host) = self.live.value() else {
            return;
        };
        let Some(request) = self.shell_history.request(&self.machine.id.0, host) else {
            return;
        };
        let answer = self
            .machine
            .request::<HistoryClaudeShellCommands>(request.params.clone(), cx);
        cx.spawn(async move |view, cx| {
            let answer = answer.await.map_err(|_| ());
            let _ = view.update(cx, |view, cx| {
                let current = view
                    .live
                    .value()
                    .is_some_and(|host| request.matches(&view.machine.id.0, host));
                if view.shell_history.finish(&request, answer) && current {
                    view.sync_delivery(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
