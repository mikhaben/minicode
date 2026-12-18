use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AsyncApp, Context, InteractiveElement, IntoElement, ListSizingBehavior,
    ParentElement, Pixels, SharedString, StatefulInteractiveElement, Styled, Window, div, list,
    prelude::FluentBuilder, px,
};
use minicode_app_client::rules::editor_preflight::is_equal_or_inside;
use minicode_connection::minicode_protocol::worktrees::{Worktree, WorktreeRemovalReview};
use minicode_theme::Theme;
use minicode_ui::Button;
use minicode_ui::a11y::Named;
use minicode_ui::list::{Row, RowList};
use minicode_ui::modal::{Modal, Motion, Phase};
use minicode_ui::step_dialog::{DialogLook, StepDialog};
use minicode_ui::type_scale::{PX_12, PX_13, TypeScaled};

use super::{WorktreesPage, delete_blocked, list_for_project, plural, project_id, remove_reviewed};
use crate::machine::Machine;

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
    pub(super) busy: bool,
}

#[derive(Default)]
pub(super) struct BulkResult {
    removed: usize,
    failed: BulkNotes,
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

async fn remove_checked(
    machine: &Machine,
    cwd: String,
    candidates: Vec<Worktree>,
    cx: &AsyncApp,
) -> Result<BulkResult, String> {
    let project = project_id(machine, cwd.clone(), cx).await?;
    let list = list_for_project(machine, project.clone(), cx).await?;
    let latest = list
        .worktrees
        .iter()
        .filter(|tree| !tree.is_main)
        .map(|tree| (tree.path.as_str(), tree))
        .collect::<HashMap<_, _>>();
    let mut result = BulkResult::default();
    for approved in candidates {
        let path = approved.path.as_str();
        let Some(current) = latest.get(path) else {
            result
                .failed
                .add(name(&approved), "Worktree is no longer listed");
            continue;
        };
        if approved.head != current.head
            || approved.branch != current.branch
            || approved.removal_identity != current.removal_identity
        {
            result.failed.add(
                name(&approved),
                "Worktree changed after confirmation opened",
            );
            continue;
        }
        if let Some(reason) = exclude(current) {
            result.failed.add(name(&approved), reason);
            continue;
        }
        let (Some(branch), Some(identity)) =
            (approved.branch.clone(), approved.removal_identity.clone())
        else {
            result
                .failed
                .add(name(&approved), "Checkout identity unavailable");
            continue;
        };
        let review = WorktreeRemovalReview::Clean {
            identity,
            branch,
            head: approved.head.clone(),
        };
        match remove_reviewed(machine, project.clone(), approved.path.clone(), review, cx).await {
            Ok(removed) => {
                result.removed += 1;
                if is_equal_or_inside(&cwd, path) {
                    result.next_project = removed.project_cwd.or_else(|| list.project_path.clone());
                }
            }
            Err(error) => result.failed.add(name(&approved), error),
        }
    }
    result.failed.sync();
    Ok(result)
}

impl WorktreesPage {
    pub(super) fn bulk_eligible(&self, tree: &Worktree) -> bool {
        self.bulk_exclusion(tree).is_none()
    }

    fn bulk_exclusion(&self, tree: &Worktree) -> Option<&'static str> {
        exclude(tree).or_else(|| {
            if self.session_running(tree) {
                Some("Session running")
            } else if self.session_status_unknown(tree) {
                Some("Session status unavailable")
            } else {
                None
            }
        })
    }

    pub(super) fn bulk_plan<'a>(&self, trees: impl Iterator<Item = &'a Worktree>) -> BulkRemoval {
        let mut plan = BulkRemoval::default();
        for tree in trees.filter(|tree| !tree.is_main) {
            if let Some(reason) = self.bulk_exclusion(tree) {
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
        let plan = self.bulk_plan(data.worktrees.iter());
        if plan.can_remove() {
            self.bulk = Some(plan);
            self.bulk_result = None;
            self.error = None;
            cx.notify();
        }
    }

    fn cancel_bulk(&mut self, cx: &mut Context<Self>) {
        if self.bulk.as_ref().is_some_and(|bulk| !bulk.busy) {
            self.bulk = None;
            cx.notify();
        }
    }

    fn confirm_bulk(&mut self, cx: &mut Context<Self>) {
        if !self.can_manage(cx) {
            return;
        }
        let Some(bulk) = &mut self.bulk else { return };
        if bulk.busy {
            return;
        }
        bulk.busy = true;
        let (machine, project) = (self.machine.clone(), self.project.clone());
        let candidates = bulk.candidates.clone();
        cx.spawn(async move |page, cx| {
            let result = remove_checked(&machine, project, candidates, cx).await;
            let _ = page.update(cx, |page, cx| {
                page.bulk = None;
                match result {
                    Ok(mut result) => {
                        if let Some(next_project) = result.next_project.take() {
                            page.select_project(next_project, cx);
                        } else {
                            page.refresh(cx);
                        }
                        page.bulk_result = Some(result);
                    }
                    Err(error) => {
                        page.error = Some(format!("Couldn't remove worktrees. {error}"));
                        page.refresh(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_bulk(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let bulk = self.bulk.as_ref()?;
        let count = plural(bulk.candidates.len(), "worktree", "worktrees");
        let project = self.picker.read(cx).project_display_label(cx);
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
                .disabled(bulk.busy)
                .on_click(cx.listener(|page, _, _, cx| page.cancel_bulk(cx))),
        )
        .next(
            Button::primary("worktrees-remove-all-confirm", format!("Remove {count}"))
                .danger(true)
                .disabled(!self.can_manage(cx))
                .loading(bulk.busy)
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

    pub(super) fn render_bulk_result(&self, theme: &Theme) -> Option<AnyElement> {
        let result = self.bulk_result.as_ref()?;
        let count = plural(result.removed, "worktree", "worktrees");
        let message = if result.failed.messages.is_empty() {
            format!("Removed {count}.")
        } else {
            format!(
                "Removed {count}. {} couldn’t be removed.",
                plural(result.failed.messages.len(), "worktree", "worktrees")
            )
        };
        Some(
            div()
                .id("worktrees-removal-result")
                .named(gpui::Role::Status, message.clone())
                .px(px(16.))
                .py(px(10.))
                .border_b_1()
                .border_color(theme.stroke_separator)
                .text_step(PX_12)
                .text_color(theme.text_secondary)
                .child(message)
                .when(!result.failed.messages.is_empty(), |body| {
                    body.child(
                        div()
                            .text_color(theme.needs)
                            .child(result.failed.render("worktrees-removal-failures")),
                    )
                })
                .into_any_element(),
        )
    }
}
