use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AsyncApp, Context, InteractiveElement, IntoElement, ListSizingBehavior,
    ParentElement, Pixels, SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window,
    div, list, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::editor_preflight::is_equal_or_inside;
use minicode_connection::minicode_protocol::worktrees::{
    Worktree, WorktreeRemoval, WorktreeRemovalReview,
};
use minicode_theme::Theme;
use minicode_ui::Button;
use minicode_ui::list::{Row, RowList};
use minicode_ui::modal::{Modal, Motion, Phase};
use minicode_ui::step_dialog::{DialogLook, StepDialog};
use minicode_ui::type_scale::{PX_12, PX_13, TypeScaled};

use super::{
    REMOVING, WorktreesPage, delete_blocked, list_for_project, plural, project_id, project_key,
    remove_reviewed,
};
use minicode_app_core::background::{self, Progress, Work, WorkId};
use minicode_app_core::machine::Machine;

const NOTE_HEIGHT: Pixels = px(24.);
const NOTES_MAX_HEIGHT: Pixels = px(144.);

struct BulkNotes {
    messages: Rc<Vec<SharedString>>,
    rows: RowList<usize>,
}

impl Default for BulkNotes {
    fn default() -> Self {
        Self {
            messages: Rc::new(Vec::new()),
            rows: RowList::with_uniform_item_height(NOTES_MAX_HEIGHT, NOTE_HEIGHT),
        }
    }
}

impl BulkNotes {
    fn add(&mut self, worktree: String, reason: impl AsRef<str>) {
        Rc::make_mut(&mut self.messages).push(format!("{worktree} · {}", reason.as_ref()).into());
    }

    fn sync(&mut self) {
        self.rows.sync(
            (0..self.messages.len())
                .map(|key| Row { key, signature: 0 })
                .collect(),
        );
    }

    fn render(&self, id: &'static str) -> impl IntoElement {
        let messages = Rc::clone(&self.messages);
        div()
            .relative()
            .child(
                list(self.rows.state().clone(), move |index, _, _| {
                    let message = messages[index].clone();
                    div()
                        .id((id, index))
                        .h(NOTE_HEIGHT)
                        .truncate()
                        .tooltip(minicode_ui::tooltip::tooltip(message.clone()))
                        .child(message)
                        .into_any_element()
                })
                .with_sizing_behavior(ListSizingBehavior::Infer)
                .w_full()
                .max_h(NOTES_MAX_HEIGHT),
            )
            .child(self.rows.scrollbar())
    }
}

#[derive(Default)]
pub(super) struct BulkRemoval {
    candidates: Vec<Worktree>,
    kept: BulkNotes,
}

#[derive(Default)]
struct BulkResult {
    removed: usize,
    next_project: Option<String>,
}

fn name(tree: &Worktree) -> String {
    tree.branch
        .clone()
        .unwrap_or_else(|| minicode_app_client::rules::paths::project_name(&tree.path).to_owned())
}

fn exclude(tree: &Worktree) -> Option<&'static str> {
    delete_blocked(tree).or_else(|| {
        if tree.missing {
            Some("Missing folder")
        } else {
            match (tree.dirty, tree.unpushed) {
                (Some(true), _) => Some("Uncommitted changes"),
                (_, Some(count)) if count > 0 => Some("Unpushed commits"),
                (Some(false), Some(0)) if tree.removal_identity.is_none() => {
                    Some("Checkout identity unavailable")
                }
                (Some(false), Some(0)) => None,
                _ => Some("Git status unavailable"),
            }
        }
    })
}

impl BulkRemoval {
    pub(super) fn can_remove(&self) -> bool {
        !self.candidates.is_empty()
    }
}

struct Removing {
    machine: Machine,
    project: String,
    work: WorkId,
    stopped: Rc<Cell<bool>>,
    page: WeakEntity<WorktreesPage>,
}

impl Removing {
    async fn remove_one(
        &self,
        project_id: &str,
        approved: &Worktree,
        current: Option<&Worktree>,
        cx: &AsyncApp,
    ) -> Result<WorktreeRemoval, String> {
        let current = current.ok_or("Worktree is no longer listed")?;
        if approved.head != current.head
            || approved.branch != current.branch
            || approved.removal_identity != current.removal_identity
        {
            return Err("Worktree changed after confirmation opened".into());
        }
        if let Some(reason) = exclude(current) {
            return Err(reason.into());
        }
        let (Some(branch), Some(identity)) =
            (approved.branch.clone(), approved.removal_identity.clone())
        else {
            return Err("Checkout identity unavailable".into());
        };
        let review = WorktreeRemovalReview::Clean {
            identity,
            branch,
            head: approved.head.clone(),
        };
        remove_reviewed(
            &self.machine,
            project_id.to_owned(),
            approved.path.clone(),
            review,
            cx,
        )
        .await
    }

    fn settle(&self, result: Result<BulkResult, String>, total: usize, cx: &mut App) {
        let next_project = match result {
            Ok(result) => {
                let removed = if result.removed == total {
                    plural(total, "worktree", "worktrees")
                } else {
                    format!("{} of {total} worktrees", result.removed)
                };
                background::finish(self.work, format!("Removed {removed}"), cx);
                result.next_project
            }
            Err(error) => {
                background::fail(self.work, "Couldn’t remove worktrees", error, cx);
                None
            }
        };
        let _ = self.page.update(cx, |page, cx| {
            page.left(&self.machine, &self.project, next_project, cx)
        });
        crate::resource::refresh(&self.machine, &self.project, false, cx);
    }

    async fn run(&self, candidates: &[Worktree], cx: &mut AsyncApp) -> Result<BulkResult, String> {
        let project_id = project_id(&self.machine, self.project.clone(), cx).await?;
        let list = list_for_project(&self.machine, project_id.clone(), cx).await?;
        let latest = list
            .worktrees
            .iter()
            .filter(|tree| !tree.is_main)
            .map(|tree| (tree.path.as_str(), tree))
            .collect::<HashMap<_, _>>();
        let mut result = BulkResult::default();
        for approved in candidates {
            if self.stopped.get() {
                break;
            }
            let path = approved.path.as_str();
            let removal = self
                .remove_one(&project_id, approved, latest.get(path).copied(), cx)
                .await;
            let removed = removal.is_ok();
            let refused = match removal {
                Ok(removal) => {
                    result.removed += 1;
                    if is_equal_or_inside(&self.project, path) {
                        result.next_project =
                            removal.project_cwd.or_else(|| list.project_path.clone());
                    }
                    None
                }
                Err(error) => Some((name(approved), error)),
            };
            let target = project_key(&self.machine, path);
            cx.update(|cx| background::advance(self.work, &target, refused, cx));
            if removed {
                let _ = self.page.update(cx, |page, cx| page.drop_row(path, cx));
            }
        }
        Ok(result)
    }
}

fn begin(
    machine: Machine,
    project: String,
    candidates: Rc<[Worktree]>,
    page: WeakEntity<WorktreesPage>,
    cx: &mut App,
) {
    let total = candidates.len();
    let stopped = Rc::new(Cell::new(false));
    let mut work = Work::new("Removing worktrees")
        .progress(Progress::Counted { done: 0, total })
        .targets(
            candidates
                .iter()
                .map(|tree| project_key(&machine, &tree.path)),
        )
        .retry({
            let (machine, project) = (machine.clone(), project.clone());
            let (candidates, page) = (candidates.clone(), page.clone());
            move |cx| {
                begin(
                    machine.clone(),
                    project.clone(),
                    candidates.clone(),
                    page.clone(),
                    cx,
                )
            }
        });
    if total > 1 {
        let stop = stopped.clone();
        work = work.stop(move |_| stop.set(true));
    }
    let removing = Removing {
        machine,
        project,
        work: background::start(work, cx),
        stopped,
        page,
    };
    cx.spawn(async move |cx| {
        let result = removing.run(&candidates, cx).await;
        cx.update(|cx| removing.settle(result, total, cx));
    })
    .detach();
}

impl WorktreesPage {
    pub(super) fn bulk_eligible(&self, tree: &Worktree, cx: &App) -> bool {
        self.bulk_exclusion(tree, cx).is_none()
    }

    fn bulk_exclusion(&self, tree: &Worktree, cx: &App) -> Option<&'static str> {
        exclude(tree).or_else(|| {
            if self.removing(tree, cx) {
                Some(REMOVING)
            } else if self.session_running(tree) {
                Some("Session running")
            } else if self.session_status_unknown(tree) {
                Some("Session status unavailable")
            } else {
                None
            }
        })
    }

    pub(super) fn bulk_plan<'a>(
        &self,
        trees: impl Iterator<Item = &'a Worktree>,
        cx: &App,
    ) -> BulkRemoval {
        let mut plan = BulkRemoval::default();
        for tree in trees.filter(|tree| !tree.is_main) {
            if let Some(reason) = self.bulk_exclusion(tree, cx) {
                plan.kept.add(name(tree), reason);
            } else {
                plan.candidates.push(tree.clone());
            }
        }
        plan.kept.sync();
        plan
    }

    pub(super) fn start_bulk(&mut self, cx: &mut Context<Self>) {
        if !self.can_manage(cx) || self.has_dialog() {
            return;
        }
        let Some(data) = self.data.as_ref() else {
            return;
        };
        let plan = self.bulk_plan(data.worktrees.iter(), cx);
        if plan.can_remove() {
            self.bulk = Some(plan);
            self.error = None;
            cx.notify();
        }
    }

    fn cancel_bulk(&mut self, cx: &mut Context<Self>) {
        self.bulk = None;
        cx.notify();
    }

    pub(super) fn confirm_bulk(&mut self, cx: &mut Context<Self>) {
        if !self.can_manage(cx) {
            return;
        }
        let Some(bulk) = self.bulk.take() else {
            return;
        };
        begin(
            self.machine.clone(),
            self.project.clone(),
            bulk.candidates.into(),
            cx.weak_entity(),
            cx,
        );
        cx.notify();
    }

    pub(super) fn render_bulk(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let bulk = self.bulk.as_ref()?;
        let count = plural(bulk.candidates.len(), "worktree", "worktrees");
        let project = (self.picker.display_label)(cx);
        let weak = cx.weak_entity();
        let modal = Modal {
            id: "remove-all-worktrees".into(),
            scrim: theme.scrim,
            ease: minicode_theme::MOTION.ease,
            motion: Motion::Lift,
            blur: None,
            phase: Phase::Entering,
            opening: 0,
        };
        let dialog = StepDialog::new(
            "remove-all-worktrees",
            format!("Remove {count}?"),
            Vec::new(),
            0,
            DialogLook::minicode(theme, 1.),
            modal,
            &self.focus,
            move |_: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |page, cx| page.cancel_bulk(cx));
            },
        )
        .back(
            Button::ghost("worktrees-remove-all-cancel", "Cancel")
                .on_click(cx.listener(|page, _, _, cx| page.cancel_bulk(cx))),
        )
        .next(
            Button::primary("worktrees-remove-all-confirm", format!("Remove {count}"))
                .danger(true)
                .disabled(!self.can_manage(cx))
                .on_click(cx.listener(|page, _, _, cx| page.confirm_bulk(cx))),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .text_step(PX_13)
                .text_color(theme.text_secondary)
                .child(format!("This includes eligible worktrees on every page of {project}. The main checkout stays."))
                .child("Each working copy and its files, including ignored files, can be deleted. Branches, commits and sessions are kept.")
                .when(!bulk.kept.messages.is_empty(), |body| {
                    body.child(format!("{} kept", plural(bulk.kept.messages.len(), "worktree", "worktrees")))
                        .child(div().text_step(PX_12).child(bulk.kept.render("worktrees-remove-all-kept")))
                }),
        );
        Some(dialog.into_any_element())
    }
}
