use gpui::{AsyncApp, Context};
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::sessions::{
    CommandReceipt, RuntimeMode, SessionCreateParams, SessionDraftParams, SessionMessage,
    SessionsCreate,
};
use minicode_connection::minicode_protocol::settings::FavoriteModel;
use minicode_ui::draft_files::DraftFile;

use super::workspace::{QuickWorkspace, prepare_draft_launch, prepare_launch, save_draft};
use super::{QuickComposer, QuickProject, ShowSendNotice};
use crate::composer_files::{prepare_message_files, send_files};
use crate::drafts::DraftStart;
use crate::machine::Machine;
use crate::new_session::Start;
use crate::scope::{Scope, unscoped};
use crate::workspace::held_creates::HeldCreate;
use minicode_app_core::problem::problem;

#[derive(Clone)]
pub(super) struct QuickLaunch {
    pub worktree_check: super::workspace::WorktreeCheck,
    pub machine: Machine,
    pub project: QuickProject,
    pub start: Start,
    pub picks: Vec<Start>,
    pub typed: String,
    pub text: String,
    pub draft: bool,
    pub files: Vec<DraftFile>,
    pub raw_cwd: String,
    pub workspace: QuickWorkspace,
    pub runtime_mode: RuntimeMode,
    pub undo_ms: Option<u32>,
    pub reveal: bool,
}

#[derive(Clone, Debug)]
pub struct RefusedLaunch {
    pub text: String,
    pub files: Vec<DraftFile>,
    pub error: Option<String>,
    pub project: QuickProject,
    pub workspace: QuickWorkspace,
    pub picks: Vec<Start>,
    pub created: Option<CreatedDraft>,
}

#[derive(Clone, Debug)]
pub struct CreatedDraft {
    pub session_id: String,
    pub preparation: super::workspace::DraftPreparation,
}

enum Outcome {
    Created {
        receipt: CommandReceipt,
        auto_worktree: Option<String>,
    },
    Outboxed,
    Refused {
        created: Option<Box<CreatedDraft>>,
        error: Option<String>,
    },
}

async fn run(launch: QuickLaunch, show: ShowSendNotice, cx: &mut AsyncApp) -> Outcome {
    let attempt = async {
        let machine = launch.machine.clone();
        let project_id = unscoped(&launch.project.id).1;
        let attachments = if launch.draft {
            send_files(machine.clone(), launch.files.clone(), cx).await?
        } else {
            match prepare_message_files(machine.clone(), launch.files.clone(), true, cx).await {
                Ok(prepared) => {
                    let empty = launch.text.is_empty() && prepared.attachments.is_empty();
                    if let Some(notice) = prepared.image_notice(empty) {
                        cx.update(|cx| show(notice, cx));
                    }
                    if empty {
                        return Ok(Outcome::Refused {
                            created: None,
                            error: None,
                        });
                    }
                    prepared
                        .attachments
                        .into_iter()
                        .map(|(_, attachment)| attachment)
                        .collect()
                }
                Err(notice) => {
                    cx.update(|cx| show(notice, cx));
                    return Ok(Outcome::Refused {
                        created: None,
                        error: None,
                    });
                }
            }
        };
        let prepared = cx.update(|cx| {
            let prepare = if launch.draft {
                prepare_draft_launch
            } else {
                prepare_launch
            };
            prepare(
                machine.clone(),
                project_id.clone(),
                launch.raw_cwd.clone(),
                launch.workspace.clone(),
                cx,
            )
        });
        let prepared = prepared.await?;
        cx.update(|cx| {
            super::workspace::check_worktree(
                &machine,
                Some(&launch.worktree_check),
                prepared
                    .worktree_cwd
                    .as_deref()
                    .unwrap_or_else(|| launch.workspace.checkout(&launch.raw_cwd)),
                cx,
            )
        })?;
        let auto_worktree = prepared
            .auto_worktree_branch
            .as_ref()
            .and(prepared.worktree_cwd.clone());
        let message = SessionMessage {
            text: launch.text.clone(),
            attachments: attachments.clone(),
            presentation: None,
            undo_ms: launch.undo_ms,
        };
        let created = cx.update(|cx| {
            machine.request::<SessionsCreate>(
                SessionCreateParams {
                    project_id,
                    harness: launch.start.choice.harness,
                    model: launch.start.choice.model.clone(),
                    model_settings: launch.start.choice.model_settings.clone(),
                    runtime_mode: launch.runtime_mode,
                    initial_message: (!launch.draft).then_some(message),
                    presentation: None,
                    worktree_cwd: prepared.worktree_cwd,
                    auto_worktree_branch: prepared.auto_worktree_branch,
                    agent_mode: None,
                    objectives: None,
                    attributes: Default::default(),
                    fallback_disabled: false,
                    fallback_models: Vec::new(),
                    app: None,
                },
                cx,
            )
        });
        let receipt = match created.await {
            Ok(receipt) => receipt,
            Err(CommandError::Uncertain { .. }) => return Ok(Outcome::Outboxed),
            Err(error) => return Err(problem(error)),
        };
        if launch.draft {
            let preparation = super::workspace::DraftPreparation::default();
            let saved = cx.update(|cx| {
                save_draft(
                    machine.clone(),
                    SessionDraftParams {
                        session_id: receipt.session_id.clone(),
                        text: launch.text.clone(),
                        attachments,
                        app: None,
                    },
                    Some(launch.workspace.clone()),
                    Some((
                        launch.worktree_check.clone(),
                        launch.workspace.checkout(&launch.raw_cwd).to_owned(),
                    )),
                    preparation.clone(),
                    cx,
                )
            });
            if let Err(error) = saved.await {
                return Ok(Outcome::Refused {
                    created: Some(Box::new(CreatedDraft {
                        session_id: receipt.session_id,
                        preparation,
                    })),
                    error: Some(error),
                });
            }
        }
        Ok::<_, String>(Outcome::Created {
            receipt,
            auto_worktree,
        })
    };
    attempt.await.unwrap_or_else(|error| Outcome::Refused {
        created: None,
        error: Some(error),
    })
}

impl QuickComposer {
    pub fn is_busy(&self) -> bool {
        self._launching.is_some() || !self.launches.is_empty()
    }

    pub(super) fn queue_launch(&mut self, launch: QuickLaunch, cx: &mut Context<Self>) {
        self.launches.push_back(launch);
        self.next_launch(cx);
    }

    fn next_launch(&mut self, cx: &mut Context<Self>) {
        if self._launching.is_some() {
            return;
        }
        let Some(launch) = self.launches.pop_front() else {
            return;
        };
        let show = self.host.send_notice.clone();
        self._launching = Some(cx.spawn(async move |quick, cx| {
            let outcome = run(launch.clone(), show, cx).await;
            let _gone = quick.update(cx, |quick, cx| {
                quick._launching = None;
                quick.settle(launch, outcome, cx);
                quick.next_launch(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn settle(&mut self, launch: QuickLaunch, outcome: Outcome, cx: &mut Context<Self>) {
        let QuickLaunch {
            project,
            start,
            picks,
            typed,
            files,
            workspace,
            undo_ms,
            reveal,
            ..
        } = launch;
        let receipt = match outcome {
            Outcome::Refused { created, error } => {
                self.error = error.clone();
                (self.host.refused)(
                    RefusedLaunch {
                        text: typed,
                        files,
                        error,
                        project,
                        workspace,
                        picks,
                        created: created.map(|created| *created),
                    },
                    cx,
                );
                return;
            }
            Outcome::Outboxed => None,
            Outcome::Created {
                receipt,
                auto_worktree,
            } => Some((receipt, auto_worktree)),
        };
        (self.host.remember)(&project.cwd, cx);
        let picked = start.choice;
        (self.host.remember_model)(
            FavoriteModel {
                harness: picked.harness,
                model: picked.model.clone(),
            },
            cx,
        );
        let Some((receipt, auto_worktree)) = receipt else {
            return;
        };
        let row_id = Scope {
            env: project.env.clone(),
        }
        .id(&receipt.session_id);
        if undo_ms.is_some() {
            (self.host.hold_created)(
                HeldCreate {
                    row_id: row_id.clone(),
                    command_id: receipt.command_id,
                    env: project.env,
                    project_id: project.id,
                    cwd: project.cwd,
                    auto_worktree,
                    start: DraftStart::default(),
                    picks,
                },
                cx,
            );
        }
        if reveal {
            (self.host.reveal)(row_id, cx);
        }
    }
}
