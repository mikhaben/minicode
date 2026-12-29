use super::*;

impl SessionCore {
    pub(super) async fn handle(&mut self, message: CoreMsg) {
        for message in boxed(|| self.with_history(message)).await {
            boxed(|| self.handle_with_history(message)).await;
        }
        self.arm_history_shed();
    }

    async fn handle_with_history(&mut self, message: CoreMsg) {
        let session_id = match message {
            CoreMsg::Rotation(message) => {
                boxed(|| self.rotation_message(message)).await;
                None
            }
            CoreMsg::Command {
                command,
                ctx,
                reply,
            } => {
                let session_id = command.session_id().map(str::to_owned);
                let admitted = boxed(|| self.command(command, *ctx)).await;
                let session_id = match &admitted {
                    Ok(receipt) => Some(receipt.session_id.clone()),
                    Err(_) => session_id,
                };
                let _ = reply.send(admitted);
                session_id
            }
            CoreMsg::Signal {
                session_id,
                process,
                signal,
            } => {
                boxed(|| self.signal(&session_id, process, signal)).await;
                Some(session_id)
            }
            CoreMsg::Opened {
                session_id,
                process,
                opened,
            } => {
                boxed(|| self.opened(&session_id, process, opened)).await;
                Some(session_id)
            }
            CoreMsg::Compacted {
                session_id,
                process,
                run_id,
                outcome,
            } => {
                self.answers_due = self.answers_due.saturating_sub(1);
                boxed(|| self.compacted(&session_id, process, &run_id, outcome)).await;
                Some(session_id)
            }
            CoreMsg::Rewound {
                session_id,
                process,
                run_id,
                outcome,
                input,
                original,
            } => {
                self.answers_due = self.answers_due.saturating_sub(1);
                let rewind = Rewind {
                    process,
                    run_id,
                    input,
                    original,
                };
                boxed(|| self.rewound(&session_id, rewind, outcome)).await;
                Some(session_id)
            }
            CoreMsg::QuestionKept {
                session_id,
                run_id,
                outcome,
            } => {
                boxed(|| self.question_kept(&session_id, &run_id, outcome)).await;
                Some(session_id)
            }
            CoreMsg::Responded {
                session_id,
                process,
                record,
            } => {
                if let Some(anchored) = record {
                    boxed(|| self.record_question_answer(&session_id, anchored)).await;
                }
                if let Some(current) = self
                    .runtime
                    .get_mut(&session_id)
                    .and_then(|runtime| runtime.process.as_mut())
                    .filter(|current| current.id == process)
                {
                    current.responses_pending -= 1;
                    if current.responses_pending == 0 {
                        boxed(|| self.retry_report_handoffs(&session_id)).await;
                    }
                }
                Some(session_id)
            }
            CoreMsg::Submitted {
                session_id,
                process,
                run_id,
                admission,
            } => {
                self.answers_due = self.answers_due.saturating_sub(1);
                boxed(|| self.submitted(&session_id, process, &run_id, admission)).await;
                Some(session_id)
            }
            CoreMsg::Parked {
                session_id,
                process,
                resume,
            } => {
                boxed(|| self.parked(&session_id, process, resume)).await;
                Some(session_id)
            }
            CoreMsg::InterruptRefused {
                session_id,
                process,
                run_id,
            } => {
                if self.running(&session_id).map(|run| run.id.as_str()) == run_id.as_deref()
                    && self.open_process(&session_id).map(|(open, _)| open) == Some(process)
                {
                    self.park(&session_id);
                }
                Some(session_id)
            }
            CoreMsg::NativeAdmitted {
                session_id,
                operation_id,
                admission,
                record,
            } => {
                self.native_admitted(&session_id, &operation_id, &admission, record)
                    .await;
                Some(session_id)
            }
            CoreMsg::Gone {
                session_id,
                process,
            } => {
                boxed(|| self.gone(&session_id, process)).await;
                Some(session_id)
            }
            CoreMsg::Flush { session_id } => {
                if let Some(runtime) = self.runtime.get_mut(&session_id) {
                    runtime.flush_due = false;
                }
                let _ = boxed(|| self.flush(&session_id)).await;
                Some(session_id)
            }
            CoreMsg::SendingDue {
                session_id,
                id,
                attempt,
            } => {
                boxed(|| self.sending_due(&session_id, &id, attempt)).await;
                Some(session_id)
            }
            CoreMsg::ParkDue { session_id, timer } => {
                let due = self
                    .runtime
                    .get(&session_id)
                    .and_then(|runtime| runtime.park_timer.as_ref())
                    .is_some_and(|armed| armed.is(timer));
                let idle = self
                    .state
                    .sessions
                    .get(&session_id)
                    .is_some_and(|state| state.run.is_none());
                if due && idle {
                    boxed(|| self.park_idle(&session_id)).await;
                }
                Some(session_id)
            }
            CoreMsg::IdleCompactionSetting => {
                if let Err(error) = boxed(|| self.arm_idle_compactions()).await {
                    tracing::debug!(
                        event = "sessions.idle_compaction",
                        subsystem = "sessions",
                        outcome = "skipped",
                        "{error}"
                    );
                }
                None
            }
            CoreMsg::IdleCompactionDue { session_id, timer } => {
                boxed(|| self.idle_compaction_due(&session_id, timer)).await;
                Some(session_id)
            }
            CoreMsg::AutoArchiveTick => {
                boxed(|| self.auto_archive_tick()).await;
                None
            }
            CoreMsg::AutoArchiveCandidate { policy, session_id } => {
                boxed(|| self.auto_archive_candidate(policy, &session_id)).await;
                Some(session_id)
            }
            CoreMsg::WakeGraceDue { session_id, timer } => {
                let due = self
                    .runtime
                    .get(&session_id)
                    .and_then(|runtime| runtime.wake_timer.as_ref())
                    .is_some_and(|armed| armed.is(timer));
                let quiet = self
                    .state
                    .sessions
                    .get(&session_id)
                    .is_some_and(|state| state.run.is_none() && state.native_agents == 0);
                if due && quiet {
                    self.end_wake(&session_id);
                }
                Some(session_id)
            }
            CoreMsg::HeldBannerDue { session_id, timer } => {
                if let Some(hold) = self
                    .held_banners
                    .get_mut(&session_id)
                    .and_then(|held| held.background.as_mut())
                {
                    hold.timer_fired(timer);
                }
                self.ring_held_banner(&session_id).await;
                Some(session_id)
            }
            CoreMsg::UsageResumeDue { session_id, timer } => {
                boxed(|| self.usage_resume_due(&session_id, timer)).await;
                Some(session_id)
            }
            CoreMsg::UsageResetFound {
                session_id,
                run_id,
                resets_at,
            } => {
                boxed(|| self.usage_reset_found(&session_id, run_id, resets_at)).await;
                Some(session_id)
            }
            CoreMsg::UsageRecoveryCheck => {
                boxed(|| self.reconcile_usage_limits()).await;
                None
            }
            CoreMsg::HistoryQuiet => {
                self.shed_quiet_histories();
                None
            }
            CoreMsg::HistoryUnwatched => None,
            CoreMsg::HistoryRetry { session_id } => Some(session_id),
            CoreMsg::RetrySettle {
                session_id,
                run_id,
                outcome,
            } => {
                boxed(|| self.retry_settle(&session_id, &run_id, outcome)).await;
                Some(session_id)
            }
            CoreMsg::Models { harness, models } => {
                self.state.models.set(harness, models);
                None
            }
            CoreMsg::CatalogModels {
                harness,
                models,
                version,
            } => {
                self.catalogs
                    .with_current(&version, || self.state.models.set(harness, models));
                None
            }
            CoreMsg::Titled {
                session_id,
                expected,
                title,
                linked,
            } => {
                boxed(|| self.titled(&session_id, &expected, title.as_deref(), linked)).await;
                Some(session_id)
            }
            CoreMsg::CheckpointEnsured {
                session_id,
                run_id,
                notice,
            } => {
                boxed(|| self.checkpoint_ensured(&session_id, run_id, notice)).await;
                Some(session_id)
            }
            CoreMsg::CheckpointDone {
                session_id,
                run_id,
                cwd,
                outcome,
            } => {
                boxed(|| self.checkpoint_done(&session_id, run_id, cwd, outcome)).await;
                Some(session_id)
            }
            CoreMsg::CheckpointChanged { session_id, cwd } => {
                boxed(|| self.checkpoint_changed(&session_id, cwd)).await;
                Some(session_id)
            }
            CoreMsg::Lifecycle(message) => {
                self.reports_dirty = true;
                boxed(|| self.lifecycle(message)).await
            }
            CoreMsg::Worktrees(message) => {
                self.reports_dirty = true;
                boxed(|| self.worktrees(message)).await
            }
            CoreMsg::Agents(message) => boxed(|| self.agents(message)).await,
            CoreMsg::Visuals(message) => boxed(|| self.visuals(message)).await,
            #[cfg(test)]
            CoreMsg::Inspect(inspection) => {
                inspection.run(self);
                None
            }
            CoreMsg::Shutdown { done } => {
                self.begin_shutdown(done);
                let held: Vec<String> = self.held_banners.keys().cloned().collect();
                for session_id in held {
                    self.ring_held_banner(&session_id).await;
                }
                None
            }
            CoreMsg::ClientDetached { client_id } => {
                boxed(|| self.end_holds(Some(&client_id))).await;
                None
            }
            CoreMsg::HoldsLost => {
                boxed(|| self.end_holds(None)).await;
                None
            }
            CoreMsg::FenceReleased => {
                boxed(|| self.fence_released()).await;
                None
            }
            CoreMsg::Steered {
                session_id,
                run_id,
                outcome,
            } => {
                self.answers_due = self.answers_due.saturating_sub(1);
                boxed(|| self.steered(&session_id, &run_id, outcome)).await;
                Some(session_id)
            }
            CoreMsg::SafeInputPrepared {
                session_id,
                id,
                prepared,
            } => {
                boxed(|| self.safe_input_prepared(&session_id, &id, prepared)).await;
                Some(session_id)
            }
            CoreMsg::SafeInputWritten {
                session_id,
                id,
                outcome,
            } => {
                boxed(|| self.safe_input_written(&session_id, &id, outcome)).await;
                Some(session_id)
            }
            CoreMsg::Prepared {
                session_id,
                run_id,
                prepared,
            } => {
                boxed(|| self.prepared(&session_id, &run_id, prepared)).await;
                Some(session_id)
            }
            CoreMsg::SteerPrepared {
                session_id,
                steer_id,
                prepared,
            } => {
                boxed(|| self.steer_prepared(&session_id, &steer_id, prepared)).await;
                Some(session_id)
            }
        };
        if let Some(session_id) = session_id
            && (!self.history_shed(&session_id) || self.load(&session_id).await.is_ok())
        {
            self.history_used(&session_id);
            self.end_stale_grant(&session_id);
            self.answer_stops(&session_id);
            if self
                .state
                .sessions
                .get(&session_id)
                .is_some_and(|s| s.drain_after_pause)
            {
                boxed(|| self.resume_released_queue(&session_id)).await;
            }
            self.track_usage_limit(&session_id);
            if let Err(error) = self.track_idle_compaction(&session_id).await {
                tracing::debug!(
                    event = "sessions.idle_compaction",
                    subsystem = "sessions",
                    outcome = "skipped",
                    "{error}"
                );
            }
            self.sync_interaction(&session_id).await;
            self.release_if_idle(&session_id);
            self.rotation_changes.send_replace(());
        }
        self.deliver_reports().await;
        self.release_idle_sessions();
    }
}
