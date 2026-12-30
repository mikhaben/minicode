use gpui::{
    AnyElement, Context, EventEmitter, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled, Task, Window,
    div, prelude::FluentBuilder, px,
};
use minicode_connection::minicode_protocol::ForgeId;
use minicode_connection::minicode_protocol::inbox::{
    GithubPrActionParams, InboxGithubPrAction, InboxItem, PrAction,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::popover::{Anchor, AnchorSlot, PopoverOptions};
use minicode_ui::theme::theme;

use minicode_app_core::machine::Machine;
use minicode_source_control::changes::spinner;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, TypeScaled};

pub const MERGE_QUEUED: &str = "Merge queued or auto-merge enabled.";
const MERGE_MENU_WIDTH: f32 = 260.;
const CONFIRM_WIDTH: f32 = 320.;

pub const MERGE_OPTIONS: [(PrAction, &str, &str); 3] = [
    (
        PrAction::Merge,
        "Create a merge commit",
        "Add every commit to the base branch.",
    ),
    (
        PrAction::Squash,
        "Squash and merge",
        "Combine the commits into one.",
    ),
    (
        PrAction::Rebase,
        "Rebase and merge",
        "Add the commits without a merge commit.",
    ),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionCopy {
    pub title: &'static str,
    pub detail: String,
    pub confirm: &'static str,
    pub progress: &'static str,
}

pub fn is_merge(action: PrAction) -> bool {
    matches!(
        action,
        PrAction::Merge | PrAction::Squash | PrAction::Rebase
    )
}

pub fn action_copy(action: PrAction, base: &str, head: &str) -> ActionCopy {
    let source = if head.is_empty() {
        "this branch".to_owned()
    } else {
        format!("“{head}”")
    };
    let destination = if base.is_empty() {
        "the base branch".to_owned()
    } else {
        format!("“{base}”")
    };
    let copy = |title, detail: String, confirm, progress| ActionCopy {
        title,
        detail,
        confirm,
        progress,
    };
    match action {
        PrAction::Merge => copy(
            "Merge this pull request?",
            format!(
                "Every commit from {source} will be added to {destination} with a merge commit."
            ),
            "Merge pull request",
            "Merging…",
        ),
        PrAction::Squash => copy(
            "Squash and merge?",
            format!("The commits from {source} will be combined into one commit on {destination}."),
            "Squash and merge",
            "Merging…",
        ),
        PrAction::Rebase => copy(
            "Rebase and merge?",
            format!("The commits from {source} will be rebased individually onto {destination}."),
            "Rebase and merge",
            "Merging…",
        ),
        PrAction::Draft => copy(
            "Convert to draft?",
            "Reviewers will see that this pull request is not ready to merge.".to_owned(),
            "Convert to draft",
            "Converting…",
        ),
        PrAction::Ready => copy(
            "Mark as ready for review?",
            "Reviewers will see that this pull request is ready for feedback.".to_owned(),
            "Ready for review",
            "Updating…",
        ),
        PrAction::Close => copy(
            "Close this pull request?",
            "The pull request will close without merging. You can reopen it later.".to_owned(),
            "Close pull request",
            "Closing…",
        ),
        PrAction::Reopen | PrAction::Unknown => copy(
            "Reopen this pull request?",
            "The pull request will return to the open state.".to_owned(),
            "Reopen pull request",
            "Reopening…",
        ),
    }
}

pub fn changed_item(item: &InboxItem, next: InboxItem) -> InboxItem {
    InboxItem {
        project_path: item.project_path.clone(),
        provider: ForgeId::new("github"),
        ..next
    }
}

pub fn merge_notice(action: PrAction, next: &InboxItem) -> Option<&'static str> {
    (is_merge(action) && !next.state.trim().eq_ignore_ascii_case("merged")).then_some(MERGE_QUEUED)
}

#[derive(Clone, Debug, PartialEq)]
pub enum PrActionsEvent {
    Changed(InboxItem),
}

pub struct PrActions {
    machine: Machine,
    item: InboxItem,
    base: String,
    head: String,
    merge: PrAction,
    menu_open: bool,
    confirming: Option<PrAction>,
    busy: bool,
    error: Option<String>,
    notice: Option<&'static str>,
    merge_anchor: AnchorSlot,
    anchors: [AnchorSlot; 4],
    _run: Option<Task<()>>,
}

impl EventEmitter<PrActionsEvent> for PrActions {}

impl PrActions {
    pub fn new(machine: Machine, item: InboxItem) -> Self {
        Self {
            machine,
            item,
            base: String::new(),
            head: String::new(),
            merge: PrAction::Merge,
            menu_open: false,
            confirming: None,
            busy: false,
            error: None,
            notice: None,
            merge_anchor: AnchorSlot::default(),
            anchors: Default::default(),
            _run: None,
        }
    }

    pub fn set_item(
        &mut self,
        item: InboxItem,
        base: String,
        head: String,
        cx: &mut Context<Self>,
    ) {
        self.item = item;
        self.base = base;
        self.head = head;
        cx.notify();
    }

    pub fn confirming(&self) -> Option<PrAction> {
        self.confirming
    }

    pub fn notice(&self) -> Option<&'static str> {
        self.notice
    }

    pub fn ask(&mut self, action: PrAction, cx: &mut Context<Self>) {
        self.menu_open = false;
        self.error = None;
        self.notice = None;
        self.confirming = Some(action);
        cx.notify();
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.confirming = None;
        self.error = None;
        cx.notify();
    }

    pub fn run(&mut self, cx: &mut Context<Self>) {
        let Some(action) = self.confirming else {
            return;
        };
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        let request = self.machine.request::<InboxGithubPrAction>(
            GithubPrActionParams {
                cwd: self.item.project_path.clone(),
                repo: self.item.repo.clone(),
                number: self.item.number,
                action,
            },
            cx,
        );
        self._run = Some(cx.spawn(async move |actions, cx| {
            let answer = request.await;
            let _ = actions.update(cx, |actions, cx| {
                actions.busy = false;
                match answer {
                    Ok(next) => {
                        actions.confirming = None;
                        actions.notice = merge_notice(action, &next);
                        let next = changed_item(&actions.item, next);
                        actions.item = next.clone();
                        cx.emit(PrActionsEvent::Changed(next));
                    }
                    Err(error) => actions.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn anchor(&self, action: PrAction) -> AnchorSlot {
        match action {
            PrAction::Merge | PrAction::Squash | PrAction::Rebase => self.merge_anchor.clone(),
            PrAction::Ready => self.anchors[0].clone(),
            PrAction::Draft => self.anchors[1].clone(),
            PrAction::Close => self.anchors[2].clone(),
            PrAction::Reopen | PrAction::Unknown => self.anchors[3].clone(),
        }
    }

    fn state_button(
        &self,
        action: PrAction,
        icon: HugeIcon,
        label: &'static str,
        danger: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy = self.busy;
        let hover = theme.fill_subtle;
        let hover_ink = if danger {
            theme.failed
        } else {
            theme.text_secondary
        };
        div()
            .id(SharedString::from(format!("pr-action-{label}")))
            .named(Role::Button, label)
            .relative()
            .flex()
            .h(px(28.))
            .items_center()
            .gap(px(6.))
            .rounded(RADIUS_DESKTOP.sm)
            .border_1()
            .border_color(theme.stroke_strong)
            .px(px(12.))
            .text_step(PX_12)
            .text_color(theme.text_secondary)
            .child(self.anchor(action).probe())
            .when(busy, |button| button.opacity(0.4))
            .when(!busy, |button| {
                button
                    .cursor_pointer()
                    .hover(move |button| button.bg(hover).text_color(hover_ink))
                    .reachable(minicode_outline(theme))
                    .on_click(cx.listener(move |actions, _, _, cx| actions.ask(action, cx)))
            })
            .child(Icon::new(icon, px(14.), theme.text_secondary))
            .child(label)
            .into_any_element()
    }

    fn merge_group(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.busy;
        let merge = self.merge;
        let label = match MERGE_OPTIONS.iter().find(|(action, ..)| *action == merge) {
            Some((PrAction::Merge, ..)) | None => "Merge pull request",
            Some((_, label, _)) => label,
        };
        let press = theme.on_accent.opacity(0.1);
        div()
            .id("pr-merge-group")
            .named(Role::Group, "Merge pull request")
            .relative()
            .flex()
            .h(px(28.))
            .overflow_hidden()
            .rounded(RADIUS_DESKTOP.sm)
            .bg(theme.accent)
            .text_color(theme.on_accent)
            .child(self.merge_anchor.probe())
            .child(
                div()
                    .id("pr-merge")
                    .named(Role::Button, label)
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(12.))
                    .text_step(PX_12)
                    .font_weight(FontWeight::MEDIUM)
                    .when(busy, |button| button.opacity(0.4))
                    .when(!busy, |button| {
                        button
                            .cursor_pointer()
                            .hover(move |button| button.bg(press))
                            .reachable(minicode_outline(theme))
                            .on_click(cx.listener(move |actions, _, _, cx| actions.ask(merge, cx)))
                    })
                    .child(Icon::new(HugeIcon::GitMerge, px(14.), theme.on_accent))
                    .child(label),
            )
            .child(
                div()
                    .id("pr-merge-options")
                    .named(Role::Button, "Merge options")
                    .tooltip(minicode_ui::tooltip::tooltip("Merge options"))
                    .flex()
                    .w(px(28.))
                    .items_center()
                    .justify_center()
                    .border_l_1()
                    .border_color(theme.on_accent.opacity(0.2))
                    .when(busy, |button| button.opacity(0.4))
                    .when(!busy, |button| {
                        button
                            .cursor_pointer()
                            .reachable(minicode_outline(theme))
                            .hover(move |button| button.bg(press))
                            .on_click(cx.listener(|actions, _, _, cx| {
                                actions.menu_open = !actions.menu_open;
                                cx.notify();
                            }))
                    })
                    .child(Icon::new(HugeIcon::ChevronDown, px(12.), theme.on_accent)),
            )
            .into_any_element()
    }

    fn merge_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let rows = MERGE_OPTIONS
            .iter()
            .map(|(action, label, description)| {
                let action = *action;
                minicode_ui::menu::picker::picker_option(
                    SharedString::from(format!("pr-merge-method-{label}")),
                    Role::MenuItemRadio,
                    minicode_ui::menu::picker::PickerOption {
                        icon: HugeIcon::GitMerge.into(),
                        icon_ink: theme.text_tertiary,
                        label: (*label).into(),
                        label_ink: theme.text,
                        detail: Some((*description).into()),
                        checked: action == self.merge,
                        state: minicode_ui::menu::picker::PickerRowState::Idle,
                    },
                    theme,
                )
                .reachable(minicode_outline(theme))
                .on_click(cx.listener(move |actions, _, _, cx| {
                    actions.merge = action;
                    actions.menu_open = false;
                    cx.notify();
                }))
            })
            .collect::<Vec<_>>();
        let actions = cx.entity().downgrade();
        minicode_ui::menu::picker::picker_popover(
            "pr-merge-menu",
            Anchor::Slot(self.merge_anchor.clone()),
        )
        .options(PopoverOptions {
            gap: px(4.),
            viewport_margin: px(4.),
            width: Some(px(MERGE_MENU_WIDTH)),
            ..PopoverOptions::default()
        })
        .autofocus()
        .on_dismiss(move |_, _, cx| {
            let _ = actions.update(cx, |actions, cx| {
                actions.menu_open = false;
                cx.notify();
            });
        })
        .child(minicode_ui::menu::picker::picker_panel().children(rows))
        .into_any_element()
    }

    fn confirmation(&self, action: PrAction, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let copy = action_copy(action, &self.base, &self.head);
        let busy = self.busy;
        let (fill, ink, hover): (Hsla, Hsla, Hsla) = match action {
            PrAction::Close => (theme.failed_soft, theme.failed, theme.failed_soft_hover),
            action if is_merge(action) => {
                (theme.done.opacity(0.2), theme.done, theme.done.opacity(0.3))
            }
            _ => (theme.accent, theme.on_accent, theme.accent_hover),
        };
        let cancel_hover = theme.fill_hover;
        let cancel_ink = theme.text;
        let actions = cx.entity().downgrade();
        minicode_ui::menu::picker::picker_popover(
            "pr-action-confirm",
            Anchor::Slot(self.anchor(action)),
        )
        .options(PopoverOptions {
            gap: px(5.),
            viewport_margin: px(12.),
            width: Some(px(CONFIRM_WIDTH)),
            ..PopoverOptions::default()
        })
        .autofocus()
        .on_dismiss(move |_, _, cx| {
            let _ = actions.update(cx, |actions, cx| actions.dismiss(cx));
        })
        .child(
            minicode_ui::menu::picker::picker_card()
                .child(
                    div()
                        .id("pr-action-confirm-body")
                        .named(Role::Dialog, copy.title)
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_step(PX_13)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text)
                                .child(copy.title),
                        )
                        .child(
                            div()
                                .text_step(PX_12)
                                .text_color(theme.text_tertiary)
                                .child(copy.detail.clone()),
                        ),
                )
                .children(self.error.clone().map(|error| {
                    div()
                        .id("pr-action-error")
                        .role(Role::Alert)
                        .mt(px(8.))
                        .text_step(PX_11)
                        .text_color(theme.failed)
                        .child(error)
                }))
                .child(
                    div()
                        .mt(px(12.))
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(
                            div()
                                .id("pr-action-cancel")
                                .named(Role::Button, "Cancel")
                                .flex()
                                .h(px(28.))
                                .items_center()
                                .rounded(RADIUS_DESKTOP.sm)
                                .px(px(12.))
                                .text_step(PX_12)
                                .text_color(theme.text_tertiary)
                                .when(busy, |button| button.opacity(0.4))
                                .when(!busy, |button| {
                                    button
                                        .cursor_pointer()
                                        .hover(move |button| {
                                            button.bg(cancel_hover).text_color(cancel_ink)
                                        })
                                        .reachable(minicode_outline(theme))
                                        .on_click(
                                            cx.listener(|actions, _, _, cx| actions.dismiss(cx)),
                                        )
                                })
                                .child("Cancel"),
                        )
                        .child(
                            div()
                                .id("pr-action-run")
                                .named(Role::Button, copy.confirm)
                                .flex()
                                .h(px(28.))
                                .items_center()
                                .gap(px(6.))
                                .rounded(RADIUS_DESKTOP.sm)
                                .px(px(12.))
                                .text_step(PX_12)
                                .font_weight(FontWeight::MEDIUM)
                                .bg(fill)
                                .text_color(ink)
                                .when(busy, |button| button.opacity(0.6))
                                .when(!busy, |button| {
                                    button
                                        .cursor_pointer()
                                        .hover(move |button| button.bg(hover))
                                        .reachable(minicode_outline(theme))
                                        .on_click(cx.listener(|actions, _, _, cx| actions.run(cx)))
                                })
                                .when(busy, |button| {
                                    button.child(spinner("pr-action-busy", 14., ink))
                                })
                                .child(if busy { copy.progress } else { copy.confirm }),
                        ),
                ),
        )
        .into_any_element()
    }
}

impl Render for PrActions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let state = self.item.state.trim().to_lowercase();
        let open = state == "open";
        let draft = self.item.draft;
        let mut row: Vec<AnyElement> = Vec::new();
        if open && !draft {
            row.push(self.merge_group(&theme, cx));
        }
        if open && draft {
            row.push(self.state_button(
                PrAction::Ready,
                HugeIcon::GitPullRequest,
                "Ready for review",
                false,
                &theme,
                cx,
            ));
        }
        if open && !draft {
            row.push(self.state_button(
                PrAction::Draft,
                HugeIcon::GitPullRequestDraft,
                "Convert to draft",
                false,
                &theme,
                cx,
            ));
        }
        if open {
            row.push(self.state_button(
                PrAction::Close,
                HugeIcon::GitPullRequestClosed,
                "Close pull request",
                true,
                &theme,
                cx,
            ));
        }
        if state == "closed" {
            row.push(self.state_button(
                PrAction::Reopen,
                HugeIcon::GitPullRequest,
                "Reopen pull request",
                false,
                &theme,
                cx,
            ));
        }
        if let Some(notice) = self.notice {
            row.push(
                div()
                    .id("pr-action-notice")
                    .role(Role::Status)
                    .text_step(PX_11)
                    .text_color(theme.text_tertiary)
                    .child(notice)
                    .into_any_element(),
            );
        }
        if self.menu_open && open && !draft {
            row.push(self.merge_menu(&theme, cx));
        }
        if let Some(action) = self.confirming {
            row.push(self.confirmation(action, &theme, cx));
        }
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .children(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_connection::minicode_protocol::inbox::InboxKind;

    fn item(state: &str, provider: &str, project: &str) -> InboxItem {
        InboxItem {
            provider: ForgeId::new(provider),
            kind: InboxKind::Pr,
            number: 7,
            title: "Item".into(),
            url: String::new(),
            state: state.into(),
            updated_at: "2026-11-05T00:00:00Z".into(),
            labels: Vec::new(),
            assignees: Vec::new(),
            draft: false,
            repo: "acme/web".into(),
            project_path: project.into(),
            state_reason: None,
            created_at: None,
            attention_reason: None,
            unread: None,
            notification_id: None,
            author: None,
            author_bot: None,
        }
    }

    #[test]
    fn action_copy_names_the_branches_and_falls_back_without_them() {
        let named = action_copy(PrAction::Squash, "main", "feat/x");
        assert_eq!(named.title, "Squash and merge?");
        assert_eq!(
            named.detail,
            "The commits from “feat/x” will be combined into one commit on “main”."
        );
        let bare = action_copy(PrAction::Merge, "", "");
        assert_eq!(
            bare.detail,
            "Every commit from this branch will be added to the base branch with a merge commit."
        );
        assert_eq!(action_copy(PrAction::Close, "", "").progress, "Closing…");
    }

    #[test]
    fn a_merge_that_does_not_land_says_it_was_queued() {
        let open = item("OPEN", "github", "");
        let merged = item("merged", "github", "");
        assert_eq!(merge_notice(PrAction::Squash, &open), Some(MERGE_QUEUED));
        assert_eq!(merge_notice(PrAction::Merge, &merged), None);
        assert_eq!(merge_notice(PrAction::Close, &open), None);
    }

    #[test]
    fn a_changed_item_keeps_its_project_and_github_provider() {
        let before = item("open", "github", "/repo");
        let next = item("closed", "gitlab", "");
        let changed = changed_item(&before, next);
        assert_eq!(changed.project_path, "/repo");
        assert_eq!(changed.provider, ForgeId::new("github"));
        assert_eq!(changed.state, "closed");
    }
}
