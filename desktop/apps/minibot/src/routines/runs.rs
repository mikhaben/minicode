use gpui::{App, Context, Window};
use minicode_app_client::rules::automation_status::fix_request;
use minicode_app_client::rules::time::{clock_times_in, format_day_time, spoken_time};
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::automations::AutomationRun;

use super::{CLOCK, RoutineCall, RoutineLeave, Routines, RunNow, now_ms};

impl Routines {
    pub fn ran(&mut self, id: &str, result: Result<(), CommandError>, cx: &mut Context<Self>) {
        match result {
            Ok(()) => {
                self.run_now.remove(id);
            }
            Err(CommandError::Uncertain { command_id }) => {
                self.run_now
                    .insert(id.to_owned(), RunNow::Uncertain(command_id));
            }
            Err(error) => {
                self.run_now
                    .insert(id.to_owned(), RunNow::Refused(error.to_string()));
            }
        }
        cx.notify();
    }

    pub fn run_now(&self, id: &str) -> Option<&RunNow> {
        self.run_now.get(id)
    }

    pub(super) fn start_run(&mut self, id: String, cx: &mut Context<Self>) {
        if matches!(
            self.run_now.get(&id),
            Some(RunNow::Pending | RunNow::Uncertain(_))
        ) {
            return;
        }
        self.run_now.insert(id.clone(), RunNow::Pending);
        self.call(RoutineCall::RunNow(id), cx);
        cx.notify();
    }

    pub(super) fn retry_run(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(RunNow::Uncertain(command_id)) = self.run_now.get(&id).cloned() else {
            return;
        };
        self.run_now.insert(id.clone(), RunNow::Pending);
        self.call(RoutineCall::RetryRunNow { id, command_id }, cx);
        cx.notify();
    }

    pub fn runs(&mut self, result: Result<Vec<AutomationRun>, String>, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            match result {
                Ok(runs) => editor.runs = Some(runs),
                Err(error) => editor.error = Some(error),
            }
        }
        cx.notify();
    }

    pub(super) fn stop_run(&mut self, session_id: String, cx: &mut Context<Self>) {
        self.call(RoutineCall::StopRun(session_id), cx);
    }

    pub(super) fn can_leave(&self) -> bool {
        self.leave.is_some()
    }

    pub(super) fn leave_to(&self, leave: RoutineLeave, window: &mut Window, cx: &mut App) {
        if let Some(to) = self.leave.clone() {
            window.defer(cx, move |window, cx| to(leave, window, cx));
        }
    }

    pub(super) fn fix_text(&self, id: &str) -> Option<String> {
        let routine = self
            .routines
            .iter()
            .flatten()
            .find(|row| row.definition.id == id)?;
        let now = now_ms();
        Some(fix_request(
            &[routine],
            |at| {
                spoken_time(
                    &format_day_time(at, now, CLOCK, &self.tz, self.text.as_ref()),
                    true,
                )
            },
            |reason| clock_times_in(reason, CLOCK, self.text.as_ref()),
        ))
    }
}
