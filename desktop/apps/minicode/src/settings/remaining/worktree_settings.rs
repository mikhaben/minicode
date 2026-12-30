use crate::machine::Machine;
use gpui::{
    AppContext, Context, Entity, IntoElement, Render, Subscription, Window, div, prelude::*,
};
use minicode_source_control::worktrees::WorktreesPage;

pub struct WorktreeSettings {
    reveal: crate::settings::search::Reveal,
    policy: Entity<super::worktree_policy::WorktreePolicy>,
    _policy: Subscription,
    worktrees: Entity<WorktreesPage>,
    _page: Subscription,
}

impl WorktreeSettings {
    pub fn new(machine: Machine, cwd: String, local: bool, cx: &mut Context<Self>) -> Self {
        let policy = cx.new(|cx| super::worktree_policy::WorktreePolicy::new(machine.clone(), cx));
        let policy_watch = cx.observe(&policy, |_, _, cx| cx.notify());
        let worktrees = cx.new(|cx| {
            WorktreesPage::new(
                machine.clone(),
                cwd,
                local,
                crate::project_picker::worktree_picker,
                cx,
            )
        });
        let page = cx.observe(&worktrees, |page: &mut Self, worktrees, cx| {
            let machine = worktrees.read(cx).machine().clone();
            if page.policy.read(cx).machine_id(cx) != machine.id {
                let reveal = page.reveal.clone();
                page.policy = cx.new(|cx| {
                    let mut policy = super::worktree_policy::WorktreePolicy::new(machine, cx);
                    policy.reveal = reveal;
                    policy
                });
                page._policy = cx.observe(&page.policy, |_, _, cx| cx.notify());
            }
            cx.notify();
        });
        Self {
            reveal: Default::default(),
            policy,
            _policy: policy_watch,
            worktrees,
            _page: page,
        }
    }

    #[cfg(test)]
    pub(super) fn loaded_for_capture(&self, cx: &gpui::App) -> bool {
        self.policy.read(cx).loaded_for_capture(cx) && self.worktrees.read(cx).data().is_some()
    }

    pub fn project<'a>(&'a self, cx: &'a gpui::App) -> &'a str {
        self.worktrees.read(cx).project()
    }

    pub(crate) fn set_reveal(
        &mut self,
        reveal: crate::settings::search::Reveal,
        cx: &mut Context<Self>,
    ) {
        self.reveal = reveal.clone();
        self.policy.update(cx, |policy, _| policy.reveal = reveal);
    }

    pub fn set_machines(&mut self, machines: Vec<Machine>, cx: &mut Context<Self>) {
        self.worktrees
            .update(cx, |page, cx| page.set_machines(machines, cx));
    }
}

impl Render for WorktreeSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(super::look(cx).group_gap)
            .child(self.policy.clone())
            .child(self.worktrees.clone())
    }
}

#[cfg(test)]
mod tests;
