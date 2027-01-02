use std::path::Path;

use gpui::{
    App, ClickEvent, Context, FontWeight, InteractiveElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::paths::trim_slash;
use minicode_app_client::rules::time::{AgoStyle, format_ago};
use minicode_connection::minicode_protocol::worktrees::Worktree;
use minicode_theme::Theme;
use minicode_ui::badge::{Badge, BadgeTone};
use minicode_ui::controls::SettingsListRow;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::type_scale::{PX_11, PX_13, TypeScaled};
use minicode_ui::{IconButton, IconButtonSize};

use super::{REMOVING, WorktreesPage, delete_blocked, plural, status_word};

impl WorktreesPage {
    pub(super) fn render_row(
        &self,
        tree: &Worktree,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> SettingsListRow {
        let running = self.session_running(tree);
        let removing = self.removing(tree, cx);
        let blocked = removing
            .then_some(REMOVING)
            .or_else(|| delete_blocked(tree))
            .or(running.then_some("Wait for the running session to finish"));
        let count = tree.session_ids.len();
        let path = tree.path.clone();
        let reveal_path = tree.path.clone();
        let label = tree.branch.clone().unwrap_or_else(|| "worktree".into());
        let remove_name = if tree.missing {
            format!("Remove worktree record {label}")
        } else {
            format!("Delete {label}")
        };
        let can_delete = blocked.is_none() && self.can_manage(cx);
        let selected = trim_slash(&tree.path) == trim_slash(&self.project);
        let branch = tree.branch.clone().unwrap_or_else(|| {
            format!(
                "Detached at {}",
                tree.head.chars().take(7).collect::<String>()
            )
        });
        let (status, tone) = match (removing, tree.missing, tree.dirty) {
            (true, _, _) => (REMOVING, BadgeTone::Neutral),
            (_, true, _) | (_, false, Some(true)) => (status_word(tree), BadgeTone::Warn),
            (_, false, Some(false)) => (status_word(tree), BadgeTone::Ok),
            (_, false, None) => (status_word(tree), BadgeTone::Neutral),
        };
        let row = SettingsListRow::new()
            .child(Icon::new(HugeIcon::GitBranch, px(16.), theme.text_tertiary))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_step(PX_13)
                            .font_weight(FontWeight::MEDIUM)
                            .truncate()
                            .child(branch),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("worktree-path-{}", tree.path)))
                            .tooltip(minicode_ui::tooltip::tooltip(tree.path.clone()))
                            .mt(px(2.))
                            .text_step(PX_11)
                            .text_color(theme.text_tertiary)
                            .truncate()
                            .child(tree.path.clone()),
                    ),
            )
            .child(
                div()
                    .max_w(gpui::relative(0.44))
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .items_center()
                    .gap_x(px(12.))
                    .gap_y(px(2.))
                    .text_step(PX_11)
                    .text_color(theme.text_tertiary)
                    .child(plural(count, "session", "sessions"))
                    .child(
                        Badge::new(format!("worktree-status-{}", tree.path), status)
                            .tone(tone)
                            .dot(true),
                    )
                    .children(tree.unpushed.filter(|count| *count > 0).map(|count| {
                        format!(
                            "{count} unpushed {}",
                            if count == 1 { "commit" } else { "commits" }
                        )
                    }))
                    .when(tree.locked, |row| row.child("Locked in Git"))
                    .when(selected, |row| row.child("Selected project folder"))
                    .when(running, |row| {
                        row.child(div().text_color(theme.needs).child("Session running"))
                    })
                    .when(!running && self.session_status_unknown(tree), |row| {
                        row.child("Session status unavailable")
                    }),
            )
            .children(tree.created_at.map(|created_at| {
                div()
                    .debug_selector(|| "worktree-created-time".to_owned())
                    .text_step(PX_11)
                    .text_color(theme.text_faint)
                    .child(format_ago(
                        created_at,
                        jiff::Timestamp::now().as_millisecond(),
                        AgoStyle::Compact,
                        &jiff::tz::TimeZone::system(),
                        &*minicode_app_core::clock::system_dates(),
                    ))
            }));
        let row = if self.local {
            row.child(
                IconButton::new(
                    format!("worktree-reveal-{}", tree.path),
                    HugeIcon::FolderOpen,
                    px(16.),
                    format!("Reveal {label}"),
                )
                .size(IconButtonSize::Large)
                .disabled(tree.missing)
                .on_click(move |_: &ClickEvent, _, cx: &mut App| {
                    cx.reveal_path(Path::new(&reveal_path))
                }),
            )
        } else {
            row
        };
        row.child(
            div()
                .id(SharedString::from(format!(
                    "worktree-delete-wrap-{}",
                    tree.path
                )))
                .debug_selector(move || format!("worktree-delete-{label}"))
                .when_some(blocked, |button, reason| {
                    button.tooltip(minicode_ui::tooltip::tooltip(reason))
                })
                .child(
                    IconButton::new(
                        format!("worktree-delete-{}", tree.path),
                        HugeIcon::Trash2,
                        px(16.),
                        remove_name,
                    )
                    .size(IconButtonSize::Large)
                    .danger(true)
                    .disabled(!can_delete)
                    .on_click(cx.listener(
                        move |page, _: &ClickEvent, _, cx| {
                            page.start_delete(&path, cx);
                        },
                    )),
                ),
        )
    }
}
