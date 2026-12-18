use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, Entity, EventEmitter, Subscription, Task, Window, div, prelude::*,
};
use minicode_connection::minicode_protocol::git::{
    GitChangedFile, GitCommitFileDiffMethod, GitCommitFileParams, GitCommitFilesMethod,
    GitCommitParams,
};
use minicode_ui::theme::theme;

use crate::machine::Machine;
use crate::source_control::diff_loader::{
    DiffState, Land, Read, diff_state, has_project, read_all, read_diff,
};
use crate::source_control::diff_view::{DiffEvent, DiffFileModel, DiffSummary, DiffView};
use crate::source_control::problem;
use crate::source_control::working_tree_diff::{LoadedDiff, file_diff_message};

pub const COMMIT_ERROR_TITLE: &str = "Couldn’t load commit";
const NO_TEXTUAL_DIFF: &str = "No textual diff";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommitDiffEvent {
    Comment(String),
}

pub fn readonly_models(
    files: &[GitChangedFile],
    loaded: &HashMap<String, LoadedDiff>,
) -> Vec<DiffFileModel> {
    files
        .iter()
        .map(|file| {
            let diff = loaded.get(&file.relative);
            let unified = diff.and_then(|diff| diff.unified.as_ref());
            DiffFileModel {
                id: file.relative.clone(),
                path: file.path.clone(),
                label: file.relative.clone(),
                binary: diff.is_some_and(|diff| diff.binary),
                too_large: diff.is_some_and(|diff| diff.too_large),
                empty_message: file_diff_message(diff, NO_TEXTUAL_DIFF),
                additions: unified.map_or(file.additions, |unified| unified.additions),
                deletions: unified.map_or(file.deletions, |unified| unified.deletions),
                blocks: unified.map_or_else(Arc::default, |unified| unified.blocks.clone()),
                lines: unified.map_or_else(Arc::default, |unified| unified.lines.clone()),
                can_stage: false,
                can_discard: false,
                can_stage_hunk: false,
            }
        })
        .collect()
}

pub struct CommitDiff {
    cwd: String,
    files: Option<Vec<GitChangedFile>>,
    loaded: HashMap<String, LoadedDiff>,
    error: Option<String>,
    view: Entity<DiffView>,
    _loading: Vec<Task<()>>,
    _subscription: Subscription,
}

impl EventEmitter<CommitDiffEvent> for CommitDiff {}

impl CommitDiff {
    pub fn new(machine: Machine, cwd: String, sha: String, cx: &mut Context<Self>) -> Self {
        let view = cx.new(|_| DiffView::new());
        let subscription = cx.subscribe(&view, |_, _, event: &DiffEvent, cx| {
            if let DiffEvent::Comment(text) = event {
                cx.emit(CommitDiffEvent::Comment(text.clone()));
            }
        });
        let mut diff = Self {
            cwd,
            files: None,
            loaded: HashMap::new(),
            error: None,
            view,
            _loading: Vec::new(),
            _subscription: subscription,
        };
        if diff.has_project() && !sha.is_empty() {
            diff.load(machine, sha, cx);
        } else {
            diff.files = Some(Vec::new());
        }
        diff
    }

    fn has_project(&self) -> bool {
        has_project(&self.cwd)
    }

    pub fn files(&self) -> Option<&[GitChangedFile]> {
        self.files.as_deref()
    }

    pub fn loaded(&self, relative: &str) -> Option<&LoadedDiff> {
        self.loaded.get(relative)
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn view(&self) -> &Entity<DiffView> {
        &self.view
    }

    fn load(&mut self, machine: Machine, sha: String, cx: &mut Context<Self>) {
        let cwd = self.cwd.clone();
        let listed = machine.request::<GitCommitFilesMethod>(
            GitCommitParams {
                cwd: cwd.clone(),
                sha: sha.clone(),
            },
            cx,
        );
        self._loading = vec![cx.spawn(async move |diff, cx| {
            let listed = listed.await;
            let _ = diff.update(cx, |diff, cx| match listed {
                Ok(listed) => {
                    let queue = listed
                        .files
                        .iter()
                        .map(|file| file.relative.clone())
                        .collect::<VecDeque<_>>();
                    diff.files = Some(listed.files);
                    diff.publish(cx);
                    let read: Read<String, LoadedDiff> = Rc::new(move |relative, cx| {
                        let request = machine.request::<GitCommitFileDiffMethod>(
                            GitCommitFileParams {
                                cwd: cwd.clone(),
                                sha: sha.clone(),
                                relative: relative.clone(),
                            },
                            cx,
                        );
                        read_diff(request, cx)
                    });
                    let land: Land<Self, String, LoadedDiff> =
                        Rc::new(|diff, relative, loaded, cx| {
                            diff.loaded.insert(relative, loaded);
                            diff.publish(cx);
                            true
                        });
                    let workers = read_all(queue, read, land, cx);
                    diff._loading.extend(workers);
                }
                Err(error) => {
                    diff.error = Some(problem(error));
                    diff.files = Some(Vec::new());
                    cx.notify();
                }
            });
        })];
    }

    fn publish(&mut self, cx: &mut Context<Self>) {
        let models = readonly_models(self.files.as_deref().unwrap_or_default(), &self.loaded);
        let summary = DiffSummary {
            file_count: Some(models.len()),
            totals: Some(models.iter().fold((0, 0), |(additions, deletions), file| {
                (additions + file.additions, deletions + file.deletions)
            })),
            notice: None,
            truncated: false,
        };
        self.view.update(cx, |view, cx| {
            view.set_files(models, cx);
            view.set_summary(summary, cx);
        });
        cx.notify();
    }
}

impl Render for CommitDiff {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let state = if !self.has_project() {
            Some(DiffState::NoProject)
        } else if let Some(error) = &self.error {
            Some(DiffState::Failed {
                title: COMMIT_ERROR_TITLE,
                error,
            })
        } else if self.files.is_none() {
            Some(DiffState::Loading {
                spinner: "commit-diff-loading",
            })
        } else {
            None
        };
        if let Some(state) = state {
            return diff_state(&theme, None, state);
        }
        let view: AnyElement = self.view.clone().into_any_element();
        div().size_full().child(view).into_any_element()
    }
}
