use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, Entity, EventEmitter, Subscription, Task, Window, div, prelude::*,
};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::checkpoints::{
    CheckpointFile, CheckpointFileParams, CheckpointLocation, CheckpointStatus,
    CheckpointsFileDiff, CheckpointsStatus,
};
use minicode_connection::minicode_protocol::sessions::{
    SessionTopic, SessionTopicParams, SessionView as TopicView,
};
use minicode_ui::theme::theme;

use crate::live::{LiveSession, Synced};
use crate::machine::Machine;
use crate::source_control::diff_loader::{
    DiffState, Land, Read, diff_state, has_project, read_all, unified,
};
use crate::source_control::diff_view::{DiffEvent, DiffFileModel, DiffSummary, DiffView};
use crate::source_control::working_tree_diff::LoadedUnified;

const NO_TEXT_DIFF: &str = "No textual diff";
const LOADING: &str = "Loading…";
const ERROR_TITLE: &str = "Couldn’t load session changes";
const EMPTY: &str = "No session changes";

#[derive(Clone, Debug)]
pub struct LoadedCheckpoint {
    pub binary: bool,
    pub too_large: bool,
    pub unified: Option<LoadedUnified>,
    pub segments: Option<Vec<LoadedUnified>>,
    pub error: Option<String>,
}

fn file_message(diff: Option<&LoadedCheckpoint>) -> Option<String> {
    let Some(diff) = diff else {
        return Some(LOADING.to_owned());
    };
    if let Some(error) = &diff.error {
        return Some(error.clone());
    }
    let unchanged = diff
        .unified
        .as_ref()
        .is_some_and(|unified| unified.additions == 0 && unified.deletions == 0);
    (unchanged && !diff.binary).then(|| NO_TEXT_DIFF.to_owned())
}

pub fn prioritized(files: &[CheckpointFile], focus: Option<&str>) -> Vec<CheckpointFile> {
    let focused = focus.and_then(|focus| {
        files
            .iter()
            .position(|file| file.path == focus || file.relative == focus)
    });
    let mut ordered = files.to_vec();
    if let Some(at) = focused {
        let file = ordered.remove(at);
        ordered.insert(0, file);
    }
    ordered
}

pub fn readonly_models(
    files: &[CheckpointFile],
    loaded: &HashMap<String, LoadedCheckpoint>,
) -> Vec<DiffFileModel> {
    files
        .iter()
        .flat_map(|file| {
            let diff = loaded.get(&file.relative);
            let message = file_message(diff);
            if let Some(segments) = diff.and_then(|diff| diff.segments.as_ref()) {
                let count = segments.len();
                return segments
                    .iter()
                    .enumerate()
                    .map(|(index, segment)| DiffFileModel {
                        id: format!("{}#{index}", file.relative),
                        path: file.path.clone(),
                        label: format!("{} \u{b7} {}/{count}", file.relative, index + 1),
                        binary: false,
                        too_large: false,
                        empty_message: message.clone(),
                        additions: segment.additions,
                        deletions: segment.deletions,
                        blocks: segment.blocks.clone(),
                        lines: segment.lines.clone(),
                        can_stage: false,
                        can_discard: false,
                        can_stage_hunk: false,
                    })
                    .collect::<Vec<_>>();
            }
            let unified = diff.and_then(|diff| diff.unified.as_ref());
            vec![DiffFileModel {
                id: file.relative.clone(),
                path: file.path.clone(),
                label: file.relative.clone(),
                binary: diff.is_some_and(|diff| diff.binary),
                too_large: diff.is_some_and(|diff| diff.too_large),
                empty_message: message,
                additions: unified.map_or(file.additions, |unified| unified.additions),
                deletions: unified.map_or(file.deletions, |unified| unified.deletions),
                blocks: unified.map_or_else(Arc::default, |unified| unified.blocks.clone()),
                lines: unified.map_or_else(Arc::default, |unified| unified.lines.clone()),
                can_stage: false,
                can_discard: false,
                can_stage_hunk: false,
            }]
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionChangesEvent {
    Comment(String),
}

pub struct SessionChangesDiff {
    machine: Machine,
    cwd: String,
    session_id: String,
    focus_path: Option<String>,
    files: Option<Vec<CheckpointFile>>,
    loaded: HashMap<String, LoadedCheckpoint>,
    error: Option<String>,
    generation: usize,
    checkpoint: Option<Option<CheckpointStatus>>,
    live: LiveSession,
    view: Entity<DiffView>,
    loading: Vec<Task<()>>,
    _follow: Task<()>,
    _view: Subscription,
}

impl EventEmitter<SessionChangesEvent> for SessionChangesDiff {}

impl SessionChangesDiff {
    pub fn new(
        machine: Machine,
        cwd: String,
        session_id: String,
        focus_path: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let view = cx.new(|_| DiffView::new());
        let events = cx.subscribe(&view, |_, _, event: &DiffEvent, cx| {
            if let DiffEvent::Comment(text) = event {
                cx.emit(SessionChangesEvent::Comment(text.clone()));
            }
        });
        let follow = Self::follow(session_id.clone(), cx);
        let mut diff = Self {
            machine,
            cwd,
            session_id,
            focus_path,
            files: None,
            loaded: HashMap::new(),
            error: None,
            generation: 0,
            checkpoint: None,
            live: LiveSession::default(),
            view,
            loading: Vec::new(),
            _follow: follow,
            _view: events,
        };
        diff.reload(cx);
        diff
    }

    fn has_project(&self) -> bool {
        has_project(&self.cwd) && !self.session_id.is_empty()
    }

    pub fn set_focus(&mut self, focus_path: Option<String>, cx: &mut Context<Self>) {
        self.focus_path = focus_path;
        self.publish(cx);
    }

    fn follow(session_id: String, cx: &mut Context<Self>) -> Task<()> {
        let params = SessionTopicParams {
            session_id,
            view: TopicView::Chat,
            app: None,
            window: None,
        };
        cx.spawn(async move |diff, cx| {
            loop {
                let subscribed = diff.update(cx, |diff, cx| {
                    diff.machine.subscribe::<SessionTopic>(params.clone(), cx)
                });
                let Ok(Ok(mut subscription)) = subscribed else {
                    return;
                };
                let mut resubscribe = false;
                while let Some(step) = subscription.next().await {
                    let followed = diff.update(cx, |diff, cx| match step {
                        Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                            if diff.live.apply(data) == Synced::Resubscribe {
                                return false;
                            }
                            diff.checkpoint_changed(cx);
                            true
                        }
                        _ => true,
                    });
                    match followed {
                        Ok(true) => {}
                        Ok(false) => {
                            resubscribe = true;
                            break;
                        }
                        Err(_) => return,
                    }
                }
                if !resubscribe {
                    return;
                }
            }
        })
    }

    fn checkpoint_changed(&mut self, cx: &mut Context<Self>) {
        let checkpoint = self.live.value().map(|host| host.checkpoint.clone());
        let Some(checkpoint) = checkpoint else { return };
        let known = self.checkpoint.replace(checkpoint.clone());
        if known.is_some_and(|known| known != checkpoint) {
            self.reload(cx);
        }
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if !self.has_project() {
            self.files = Some(Vec::new());
            cx.notify();
            return;
        }
        self.generation += 1;
        let generation = self.generation;
        self.files = None;
        self.loaded.clear();
        let request = self.machine.request::<CheckpointsStatus>(
            CheckpointLocation {
                session_id: self.session_id.clone(),
                cwd: self.cwd.clone(),
                app: None,
            },
            cx,
        );
        cx.notify();
        self.loading = vec![cx.spawn(async move |diff, cx| {
            let result = request.await;
            let _gone = diff.update(cx, |diff, cx| {
                if diff.generation != generation {
                    return;
                }
                match result {
                    Ok(status) => diff.status_loaded(status.files, generation, cx),
                    Err(error) => {
                        diff.error = Some(error.to_string());
                        diff.files = Some(Vec::new());
                        cx.notify();
                    }
                }
            });
        })];
    }

    fn status_loaded(
        &mut self,
        files: Vec<CheckpointFile>,
        generation: usize,
        cx: &mut Context<Self>,
    ) {
        let queue: VecDeque<String> = prioritized(&files, self.focus_path.as_deref())
            .into_iter()
            .map(|file| file.relative)
            .collect();
        self.files = Some(files);
        self.error = None;
        self.publish(cx);
        let (machine, cwd, session_id) = (
            self.machine.clone(),
            self.cwd.clone(),
            self.session_id.clone(),
        );
        let read: Read<String, LoadedCheckpoint> = Rc::new(move |relative, cx| {
            let request = machine.request::<CheckpointsFileDiff>(
                CheckpointFileParams {
                    session_id: session_id.clone(),
                    cwd: cwd.clone(),
                    relative: relative.clone(),
                    app: None,
                },
                cx,
            );
            cx.spawn(async move |cx| match request.await {
                Ok(read) => {
                    cx.background_spawn(async move {
                        let text = !read.binary && !read.too_large;
                        LoadedCheckpoint {
                            binary: read.binary,
                            too_large: read.too_large,
                            unified: text.then(|| unified(&read.original, &read.current)),
                            segments: read
                                .segments
                                .filter(|segments| text && segments.len() > 1)
                                .map(|segments| {
                                    segments
                                        .iter()
                                        .map(|segment| unified(&segment.original, &segment.current))
                                        .collect()
                                }),
                            error: None,
                        }
                    })
                    .await
                }
                Err(error) => LoadedCheckpoint {
                    binary: false,
                    too_large: false,
                    unified: None,
                    segments: None,
                    error: Some(error.to_string()),
                },
            })
        });
        let land: Land<Self, String, LoadedCheckpoint> =
            Rc::new(move |diff, relative, loaded, cx| {
                if diff.generation != generation {
                    return false;
                }
                diff.loaded.insert(relative, loaded);
                diff.publish(cx);
                true
            });
        let workers = read_all(queue, read, land, cx);
        self.loading.extend(workers);
    }

    fn publish(&mut self, cx: &mut Context<Self>) {
        let Some(files) = &self.files else {
            cx.notify();
            return;
        };
        let models = readonly_models(files, &self.loaded);
        let focus = self.focus_path.as_deref().and_then(|focus| {
            models
                .iter()
                .find(|model| model.path == focus || model.label == focus)
                .map(|model| model.id.clone())
        });
        let summary = DiffSummary {
            file_count: None,
            totals: Some(models.iter().fold((0, 0), |(additions, deletions), file| {
                (additions + file.additions, deletions + file.deletions)
            })),
            notice: None,
            truncated: false,
        };
        self.view.update(cx, |view, cx| {
            view.set_files(models, cx);
            view.set_summary(summary, cx);
            view.set_focus(focus, cx);
        });
        cx.notify();
    }
}

impl Render for SessionChangesDiff {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let state = if !self.has_project() {
            Some(DiffState::NoProject)
        } else if let Some(error) = &self.error {
            Some(DiffState::Failed {
                title: ERROR_TITLE,
                error,
            })
        } else {
            match &self.files {
                None => Some(DiffState::Loading {
                    spinner: "session-changes-loading",
                }),
                Some(files) if files.is_empty() => Some(DiffState::Empty(EMPTY)),
                Some(_) => None,
            }
        };
        if let Some(state) = state {
            return diff_state(&theme, Some("session-changes-state"), state);
        }
        let view: AnyElement = self.view.clone().into_any_element();
        div().size_full().child(view).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn file(relative: &str) -> CheckpointFile {
        serde_json::from_value(json!({ "path": format!("/p/{relative}"), "relative": relative,
            "status": "modified", "additions": 4, "deletions": 1, "exact": true, "undoable": true }))
        .expect("a synthetic checkpoint file")
    }

    #[test]
    fn the_focused_file_loads_first_by_path_or_relative() {
        let files = [file("a.rs"), file("b.rs"), file("c.rs")];
        let order = |focus| -> Vec<String> {
            prioritized(&files, focus)
                .into_iter()
                .map(|file| file.relative)
                .collect()
        };
        assert_eq!(order(Some("/p/c.rs")), ["c.rs", "a.rs", "b.rs"]);
        assert_eq!(order(Some("b.rs")), ["b.rs", "a.rs", "c.rs"]);
        assert_eq!(order(None), ["a.rs", "b.rs", "c.rs"]);
    }

    #[test]
    fn a_file_split_by_other_writers_shows_one_read_only_diff_per_run() {
        let files = [file("a.rs"), file("b.rs")];
        let mut loaded = HashMap::new();
        loaded.insert(
            "a.rs".to_owned(),
            LoadedCheckpoint {
                binary: false,
                too_large: false,
                unified: Some(unified("x\n", "y\n")),
                segments: Some(vec![unified("x\n", "y\n"), unified("y\n", "z\nw\n")]),
                error: None,
            },
        );
        let models = readonly_models(&files, &loaded);
        let labels: Vec<&str> = models.iter().map(|model| model.label.as_str()).collect();
        assert_eq!(labels, ["a.rs \u{b7} 1/2", "a.rs \u{b7} 2/2", "b.rs"]);
        assert_eq!(models[2].empty_message.as_deref(), Some("Loading…"));
        assert_eq!(
            (models[2].additions, models[2].deletions),
            (4, 1),
            "an unread file keeps the status counts"
        );
        assert!(
            models
                .iter()
                .all(|model| !model.can_stage && !model.can_discard && !model.can_stage_hunk),
            "a session's review is read-only"
        );
    }

    #[gpui::test]
    fn the_review_file_count_includes_each_separate_edit_run(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let runtime = minicode_connection::runtime().expect("isolated runtime");
        let diff = cx.new(|cx| {
            let machines = cx.new(|_| {
                minicode_connection::machines::Machines::new(
                    runtime.handle().clone(),
                    minicode_app_core::client_options::client_options(),
                )
            });
            SessionChangesDiff::new(
                Machine {
                    machines,
                    id: minicode_connection::machines::MachineId::local(),
                },
                "/synthetic/project".into(),
                "synthetic-session".into(),
                None,
                cx,
            )
        });
        diff.update(cx, |diff, cx| {
            diff.files = Some(vec![file("a.rs"), file("b.rs")]);
            diff.loaded.insert(
                "a.rs".into(),
                LoadedCheckpoint {
                    binary: false,
                    too_large: false,
                    unified: None,
                    segments: Some(vec![unified("x\n", "y\n"), unified("y\n", "z\n")]),
                    error: None,
                },
            );
            diff.publish(cx);
            assert_eq!(
                diff.view.read(cx).file_count(),
                3,
                "React counts separate edit runs as separate review entries"
            );
        });
    }
}
