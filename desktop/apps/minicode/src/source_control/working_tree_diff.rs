use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, Entity, EventEmitter, Subscription, Task, Window, div, prelude::*,
};
use minicode_app_client::rules::diff::actions::stage_chunk_text;
use minicode_app_client::rules::diff::unified::UnifiedBlock;
use minicode_app_client::rules::diff::{DiffConfig, SystemClock};
use minicode_app_client::rules::git_rules::working_tree::{
    DiffSide, prioritize_working_tree_diff_entries, working_tree_diff_entries,
    working_tree_diff_entry_label, working_tree_diff_focus_id,
};
use minicode_app_client::rules::unified_line::UnifiedLine;
use minicode_connection::minicode_protocol::git::{
    GitDiffIndex, GitFileDiffMethod, GitFileDiffParams, GitStageContentsMethod,
    GitStageContentsParams,
};
use minicode_ui::theme::theme;

use crate::machine::Machine;
use crate::source_control::actions::{GitCall, Rewritten, run_call, truncation_label};
use crate::source_control::diff_loader::{
    DiffState, Land, Read, diff_state, has_project, read_all, read_diff,
};
use crate::source_control::diff_view::{DiffEvent, DiffFileModel, DiffSummary, DiffView};

const LOADING: &str = "Loading…";
const CHANGES_ERROR_TITLE: &str = "Couldn’t load changes";

#[derive(Clone, Debug)]
pub struct LoadedDiff {
    pub binary: bool,
    pub too_large: bool,
    pub original: String,
    pub current: String,
    pub unified: Option<LoadedUnified>,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct LoadedUnified {
    pub additions: u64,
    pub deletions: u64,
    pub lines: Arc<Vec<UnifiedLine>>,
    pub blocks: Arc<Vec<UnifiedBlock>>,
}

impl LoadedDiff {
    fn unchanged(&self) -> bool {
        !self.binary
            && self
                .unified
                .as_ref()
                .is_some_and(|unified| unified.additions == 0 && unified.deletions == 0)
    }
}

pub fn file_diff_message(loaded: Option<&LoadedDiff>, unchanged: &str) -> Option<String> {
    let Some(loaded) = loaded else {
        return Some(LOADING.to_owned());
    };
    if let Some(error) = &loaded.error {
        return Some(format!("Couldn’t load diff: {error}"));
    }
    loaded.unchanged().then(|| unchanged.to_owned())
}

pub fn working_tree_models(
    index: &GitDiffIndex,
    focus_kind: Option<DiffSide>,
    loaded: &HashMap<String, LoadedDiff>,
) -> Vec<DiffFileModel> {
    working_tree_diff_entries(&index.files, focus_kind)
        .iter()
        .map(|entry| {
            let file = entry.file;
            let diff = loaded.get(&entry.id);
            let unified = diff.and_then(|diff| diff.unified.as_ref());
            let index_counts =
                diff.is_some_and(|diff| diff.error.is_none()) && !(file.staged && file.unstaged);
            let unstaged = entry.kind == DiffSide::Unstaged;
            let binary = diff.is_some_and(|diff| diff.binary);
            let too_large = diff.is_some_and(|diff| diff.too_large);
            let unchanged = diff.is_some_and(LoadedDiff::unchanged);
            DiffFileModel {
                id: entry.id.clone(),
                path: file.path.clone(),
                label: working_tree_diff_entry_label(entry),
                binary,
                too_large,
                empty_message: file_diff_message(
                    diff,
                    if unstaged {
                        "No unstaged changes"
                    } else {
                        "No staged changes"
                    },
                ),
                additions: unified
                    .map_or(if index_counts { file.additions } else { 0 }, |unified| {
                        unified.additions
                    }),
                deletions: unified
                    .map_or(if index_counts { file.deletions } else { 0 }, |unified| {
                        unified.deletions
                    }),
                blocks: match unified {
                    Some(unified) if !unchanged => unified.blocks.clone(),
                    _ => Arc::default(),
                },
                lines: unified.map_or_else(Arc::default, |unified| unified.lines.clone()),
                can_stage: unstaged,
                can_discard: unstaged,
                can_stage_hunk: unstaged && !binary && !too_large,
            }
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkingDiffEvent {
    Mutated(Rewritten),
    Comment(String),
}

pub struct WorkingTreeDiff {
    machine: Machine,
    cwd: String,
    focus_path: Option<String>,
    focus_kind: Option<DiffSide>,
    index: Option<GitDiffIndex>,
    loaded: HashMap<String, LoadedDiff>,
    error: Option<String>,
    generation: usize,
    view: Entity<DiffView>,
    loading: Vec<Task<()>>,
    index_source: Option<super::resource::Binding<GitDiffIndex>>,
    acting: Option<Task<()>>,
    _subscription: Subscription,
}

impl EventEmitter<WorkingDiffEvent> for WorkingTreeDiff {}

impl WorkingTreeDiff {
    pub fn new(
        machine: Machine,
        cwd: String,
        focus_path: Option<String>,
        focus_kind: Option<DiffSide>,
        cx: &mut Context<Self>,
    ) -> Self {
        let view = cx.new(|_| DiffView::new());
        let subscription = cx.subscribe(&view, Self::view_event);
        let mut diff = Self {
            machine,
            cwd,
            focus_path,
            focus_kind,
            index: None,
            loaded: HashMap::new(),
            error: None,
            generation: 0,
            view,
            loading: Vec::new(),
            index_source: None,
            acting: None,
            _subscription: subscription,
        };
        diff.reload(cx);
        diff
    }

    fn has_project(&self) -> bool {
        has_project(&self.cwd)
    }

    pub fn set_focus(
        &mut self,
        focus_path: Option<String>,
        focus_kind: Option<DiffSide>,
        cx: &mut Context<Self>,
    ) {
        let kind_changed = self.focus_kind != focus_kind;
        self.focus_path = focus_path;
        self.focus_kind = focus_kind;
        if kind_changed {
            self.index = None;
            self.loaded.clear();
            self.reload(cx);
        } else {
            self.publish(cx);
        }
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if !self.has_project() {
            return;
        }
        let source = super::resource::index(&self.machine, &self.cwd, cx);
        let snapshot = source.read(cx).snapshot.clone();
        self.apply_index(&snapshot, cx);
        super::resource::follow(&mut self.index_source, source, Self::apply_index, cx);
    }

    fn apply_index(
        &mut self,
        snapshot: &super::resource::Snapshot<GitDiffIndex>,
        cx: &mut Context<Self>,
    ) {
        self.generation += 1;
        self.loading.clear();
        if let Some(index) = &snapshot.data {
            self.index_loaded(index.clone(), self.generation, cx);
        }
        self.error = snapshot.error.clone();
        cx.notify();
    }

    fn index_loaded(&mut self, index: GitDiffIndex, generation: usize, cx: &mut Context<Self>) {
        let entries = working_tree_diff_entries(&index.files, self.focus_kind);
        let queue: VecDeque<(String, String, bool)> = prioritize_working_tree_diff_entries(
            &entries,
            self.focus_path.as_deref(),
            self.focus_kind,
        )
        .into_iter()
        .map(|entry| {
            (
                entry.id,
                entry.file.relative.clone(),
                entry.kind == DiffSide::Staged,
            )
        })
        .collect();
        self.index = Some(index);
        self.loaded.clear();
        self.error = None;
        self.publish(cx);
        let (machine, cwd) = (self.machine.clone(), self.cwd.clone());
        let read: Read<(String, String, bool), LoadedDiff> =
            Rc::new(move |(_, relative, staged), cx| {
                let request = machine.request::<GitFileDiffMethod>(
                    GitFileDiffParams {
                        cwd: cwd.clone(),
                        relative: relative.clone(),
                        staged: *staged,
                    },
                    cx,
                );
                read_diff(request, cx)
            });
        let land: Land<Self, (String, String, bool), LoadedDiff> =
            Rc::new(move |diff, (id, _, _), loaded, cx| {
                if diff.generation != generation {
                    return false;
                }
                diff.loaded.insert(id, loaded);
                diff.publish(cx);
                true
            });
        let workers = read_all(queue, read, land, cx);
        self.loading.extend(workers);
    }

    fn publish(&mut self, cx: &mut Context<Self>) {
        let Some(index) = &self.index else {
            cx.notify();
            return;
        };
        let models = working_tree_models(index, self.focus_kind, &self.loaded);
        let entries = working_tree_diff_entries(&index.files, self.focus_kind);
        let focus_id =
            working_tree_diff_focus_id(&entries, self.focus_path.as_deref(), self.focus_kind)
                .map(str::to_owned);
        let cut = match self.focus_kind {
            Some(DiffSide::Staged) => index.staged_total,
            Some(DiffSide::Unstaged) => index.unstaged_total,
            None => index.staged_total + index.unstaged_total,
        };
        let summary = DiffSummary {
            file_count: Some(if self.focus_kind.is_some() {
                entries.len()
            } else {
                index.files.len()
            }),
            totals: Some(models.iter().fold((0, 0), |(additions, deletions), file| {
                (additions + file.additions, deletions + file.deletions)
            })),
            notice: index
                .truncated
                .then(|| truncation_label(entries.len() as u64, cut))
                .flatten(),
            truncated: false,
        };
        self.view.update(cx, |view, cx| {
            view.set_files(models, cx);
            view.set_summary(summary, cx);
            view.set_focus(focus_id, cx);
        });
        cx.notify();
    }

    fn view_event(&mut self, _: Entity<DiffView>, event: &DiffEvent, cx: &mut Context<Self>) {
        match event {
            DiffEvent::StageFile(id) => self.act(id, Action::StageFile, cx),
            DiffEvent::DiscardFile(id) => self.act(id, Action::DiscardFile, cx),
            DiffEvent::StageHunk { id, pos } => self.act(id, Action::StageHunk(*pos), cx),
            DiffEvent::Comment(text) => cx.emit(WorkingDiffEvent::Comment(text.clone())),
        }
    }

    fn act(&mut self, id: &str, action: Action, cx: &mut Context<Self>) {
        let Some(index) = &self.index else {
            return;
        };
        let entries = working_tree_diff_entries(&index.files, self.focus_kind);
        let Some(entry) = entries
            .iter()
            .find(|entry| entry.id == id && entry.kind == DiffSide::Unstaged)
        else {
            return;
        };
        let (relative, path) = (entry.file.relative.clone(), entry.file.path.clone());
        let staged_text = match action {
            Action::StageHunk(pos) => {
                let Some(loaded) = self.loaded.get(id) else {
                    return;
                };
                let clock = SystemClock;
                let Some(next) = stage_chunk_text(
                    &loaded.original,
                    &loaded.current,
                    pos as usize,
                    None,
                    &DiffConfig::unified(&clock),
                ) else {
                    return;
                };
                Some(next)
            }
            _ => None,
        };
        let (machine, cwd) = (self.machine.clone(), self.cwd.clone());
        let rewritten = match action {
            Action::DiscardFile => Rewritten::Files(vec![path]),
            _ => Rewritten::Nothing,
        };
        self.view
            .update(cx, |view, cx| view.set_busy(Some(id.to_owned()), cx));
        self.acting = Some(cx.spawn(async move |diff, cx| {
            let result = match (action, staged_text) {
                (Action::StageHunk(_), Some(contents)) => {
                    let request = cx.update(|cx| {
                        machine.request::<GitStageContentsMethod>(
                            GitStageContentsParams {
                                cwd: cwd.clone(),
                                relative,
                                contents,
                            },
                            cx,
                        )
                    });
                    request.await.map(drop)
                }
                (Action::DiscardFile, _) => {
                    run_call(&machine, &cwd, &GitCall::DiscardFile(relative), cx).await
                }
                _ => run_call(&machine, &cwd, &GitCall::StageFile(relative), cx).await,
            };
            let _ = diff.update(cx, |diff, cx| {
                diff.acting = None;
                diff.view.update(cx, |view, cx| view.set_busy(None, cx));
                if result.is_ok() {
                    cx.emit(WorkingDiffEvent::Mutated(rewritten));
                }
                diff.reload(cx);
            });
        }));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    StageFile,
    DiscardFile,
    StageHunk(u64),
}

impl Render for WorkingTreeDiff {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let state = if !self.has_project() {
            Some(DiffState::NoProject)
        } else if let Some(error) = &self.error {
            Some(DiffState::Failed {
                title: CHANGES_ERROR_TITLE,
                error,
            })
        } else if self.index.is_none() {
            Some(DiffState::Loading {
                spinner: "working-diff-loading",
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
