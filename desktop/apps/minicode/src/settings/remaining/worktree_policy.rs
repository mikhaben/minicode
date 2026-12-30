use crate::machine::Machine;
use gpui::{
    AnyElement, AppContext, Context, Entity, FocusHandle, Focusable, FontWeight, IntoElement,
    ParentElement, Render, ScrollHandle, SharedString, Subscription, Task, Window, div, point,
    prelude::*, px,
};
use minicode_app_client::rules::worktrees::{
    INACTIVE_DAYS_DEFAULT, SETTLED_DAYS_DEFAULT, cleanup_name, cleanup_outcome, worktree_days,
};
use minicode_app_core::machine_settings::Data;
use minicode_connection::minicode_protocol::settings::{
    BranchNamingMode, SettingChange, WorktreeKeepWhen,
};
use minicode_connection::minicode_protocol::worktrees::{
    CleanupEntry, CleanupParams, WorktreesCleanup,
};
use minicode_ui::controls::{
    ListDensity, Pagination, Select, SelectLook, SettingsGroup, SettingsListRow, SettingsRow,
    TableHeadLook, page_rows, table_head_look,
};
use minicode_ui::modal::{Modal, ModalFocus, Motion, Phase};
use minicode_ui::step_dialog::{DialogLook, StepDialog};
use minicode_ui::tooltip::tooltip;
use minicode_ui::type_scale::{PX_12, TypeScaled};
use minicode_ui::{Button, Field, FieldEvent, FieldKind, InputLook, TextInput};
use std::collections::{BTreeMap, BTreeSet};

enum CleanupPreview {
    Loading,
    Ready {
        entries: Vec<CleanupEntry>,
        page: usize,
        scroll: ScrollHandle,
    },
    Failed(String),
}

pub(super) fn owns(key: &str) -> bool {
    key.starts_with("worktrees.")
}

pub struct WorktreePolicy {
    data: Entity<Data>,
    fields: BTreeMap<&'static str, Entity<Field>>,
    dirty: BTreeSet<&'static str>,
    pub(super) reveal: crate::settings::search::Reveal,
    preview: Option<CleanupPreview>,
    preview_focus: ModalFocus,
    preview_return_focus: Option<FocusHandle>,
    error: Option<String>,
    _data: Subscription,
    _fields: Vec<Subscription>,
    blur: Vec<Subscription>,
    work: Option<Task<()>>,
}

impl WorktreePolicy {
    pub fn machine_id(&self, cx: &gpui::App) -> minicode_connection::machines::MachineId {
        self.data.read(cx).machine.id.clone()
    }
    #[cfg(test)]
    pub(super) fn loaded_for_capture(&self, cx: &gpui::App) -> bool {
        self.data.read(cx).loaded && !matches!(self.preview, Some(CleanupPreview::Loading))
    }

    pub fn new(machine: Machine, cx: &mut Context<Self>) -> Self {
        let data = Data::shared(machine, cx);
        let observed = cx.observe(&data, |page: &mut Self, _, cx| {
            page.sync(cx);
            cx.notify();
        });
        let mut fields = BTreeMap::new();
        let mut watched = Vec::new();
        for (key, label, kind) in [
            ("prefix", "Branch prefix", FieldKind::SingleLine),
            (
                "instructions",
                "Branch naming instructions",
                FieldKind::MultiLine,
            ),
            (
                "inactive",
                "Delete inactive worktrees",
                FieldKind::SingleLine,
            ),
            ("settled", "Delete settled worktrees", FieldKind::SingleLine),
        ] {
            let field = cx.new(|cx| {
                let mut field = Field::new(kind, cx);
                field.set_label(label);
                field.set_locator_id(format!("worktree-{key}-field"));
                field
            });
            watched.push(cx.subscribe(
                &field,
                move |page: &mut Self, _, event: &FieldEvent, cx| match event {
                    FieldEvent::Changed => {
                        page.dirty.insert(key);
                        page.error = None;
                        cx.notify();
                    }
                    FieldEvent::Submit => page.save_field(key, cx),
                    _ => {}
                },
            ));
            fields.insert(key, field);
        }
        let mut page = Self {
            data,
            fields,
            dirty: BTreeSet::new(),
            reveal: Default::default(),
            preview: None,
            preview_focus: ModalFocus::new(cx),
            preview_return_focus: None,
            error: None,
            _data: observed,
            _fields: watched,
            blur: Vec::new(),
            work: None,
        };
        page.sync(cx);
        page
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let settings = self.data.read(cx).values().daemon;
        let disabled = self
            .data
            .read(cx)
            .disabled("worktrees.branchNamingMode", cx);
        for (key, text) in [
            ("prefix", settings.worktrees_branch_prefix),
            ("instructions", settings.worktrees_branch_instructions),
            (
                "inactive",
                settings
                    .worktrees_inactive_days
                    .map_or_else(String::new, |days| days.to_string()),
            ),
            (
                "settled",
                settings
                    .worktrees_settled_days
                    .map_or_else(String::new, |days| days.to_string()),
            ),
        ] {
            if let Some(field) = self.fields.get(key) {
                let dirty = self.dirty.contains(key);
                field.update(cx, |field, cx| {
                    if !dirty {
                        field.set_text(text, cx);
                    }
                    field.set_disabled(disabled, cx);
                });
            }
        }
    }

    fn set(&mut self, change: SettingChange, cx: &mut Context<Self>) {
        self.data.update(cx, |data, cx| data.set(change, cx));
    }

    fn save_field(&mut self, key: &'static str, cx: &mut Context<Self>) {
        if !self.dirty.contains(key)
            || self
                .data
                .read(cx)
                .disabled("worktrees.branchNamingMode", cx)
        {
            return;
        }
        let text = self.fields[key].read(cx).text().to_owned();
        let change = match key {
            "prefix" => SettingChange::WorktreesBranchPrefix(text),
            "instructions" => SettingChange::WorktreesBranchInstructions(text),
            "inactive" | "settled" => {
                let days = match worktree_days(&text, key == "settled") {
                    Ok(days) => Some(days),
                    Err(error) => {
                        self.error = Some(error);
                        cx.notify();
                        return;
                    }
                };
                if key == "settled" {
                    SettingChange::WorktreesSettledDays(days)
                } else {
                    SettingChange::WorktreesInactiveDays(days)
                }
            }
            _ => return,
        };
        self.dirty.remove(key);
        self.set(change, cx);
    }

    fn select<T: Clone + PartialEq + 'static>(
        &self,
        id: &'static str,
        label: &'static str,
        options: Vec<(T, gpui::SharedString)>,
        value: T,
        change: fn(T) -> SettingChange,
        cx: &Context<Self>,
    ) -> Select<T> {
        let weak = cx.weak_entity();
        Select::new(
            id,
            label,
            options,
            value,
            SelectLook::minicode(minicode_ui::theme(cx)),
        )
        .disabled(
            self.data
                .read(cx)
                .disabled("worktrees.branchNamingMode", cx),
        )
        .on_change(move |value, _, cx| {
            let _ = weak.update(cx, |page, cx| page.set(change(value.clone()), cx));
        })
    }

    fn input(&self, key: &'static str, width: f32, cx: &Context<Self>) -> TextInput {
        let look = InputLook::minicode(minicode_ui::theme(cx));
        let look = if key == "instructions" {
            look.padded(px(8.), px(6.))
        } else {
            look
        };
        TextInput::new(
            SharedString::from(format!("worktree-{key}-input")),
            self.fields[key].clone(),
            look,
        )
        .width(px(width))
        .disabled(
            self.data
                .read(cx)
                .disabled("worktrees.branchNamingMode", cx),
        )
    }

    fn days(
        &self,
        reveal: &crate::settings::search::Reveal,
        key: &'static str,
        label: &'static str,
        value: Option<u32>,
        cx: &Context<Self>,
    ) -> SettingsRow {
        let settled = key == "settled";
        let id = if settled {
            "worktree-settled"
        } else {
            "worktree-inactive"
        };
        let toggle = super::switch(
            id,
            label,
            value.is_some(),
            self.data
                .read(cx)
                .disabled("worktrees.branchNamingMode", cx),
            cx,
            move |page, on, cx| {
                page.dirty.remove(key);
                page.error = None;
                let days = on.then_some(if settled {
                    SETTLED_DAYS_DEFAULT
                } else {
                    INACTIVE_DAYS_DEFAULT
                });
                page.set(
                    if settled {
                        SettingChange::WorktreesSettledDays(days)
                    } else {
                        SettingChange::WorktreesInactiveDays(days)
                    },
                    cx,
                )
            },
        );
        let row = SettingsRow::new(label);
        let row = match value {
            Some(_) => row.control(self.input(key, DAYS_WIDTH, cx).suffix("days")),
            None => row,
        };
        reveal.row(id, row, toggle, cx)
    }

    fn preview_cleanup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.preview.is_some() {
            return;
        }
        self.preview = Some(CleanupPreview::Loading);
        self.preview_return_focus = window.focused(cx);
        self.preview_focus.enter_after_frame(window, cx);
        let machine = self.data.read(cx).machine.clone();
        let request = machine.request::<WorktreesCleanup>(
            CleanupParams {
                project_id: None,
                apply: Some(false),
            },
            cx,
        );
        self.work = Some(cx.spawn(async move |page, cx| {
            let result = request.await;
            let _ = page.update(cx, |page, cx| {
                page.preview = Some(match result {
                    Ok(result) => CleanupPreview::Ready {
                        entries: result.entries,
                        page: 0,
                        scroll: ScrollHandle::new(),
                    },
                    Err(error) => CleanupPreview::Failed(error.to_string()),
                });
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn render_preview(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let preview = self.preview.as_ref()?;
        let theme = minicode_ui::theme(cx);
        let look = super::look(cx);
        let group = SettingsGroup::new(look);
        let owner = cx.weak_entity();
        let body = match preview {
            CleanupPreview::Loading => group.empty("Checking worktrees…").into_any_element(),
            CleanupPreview::Failed(error) => super::error(error.clone(), cx).into_any_element(),
            CleanupPreview::Ready { entries, .. } if entries.is_empty() => {
                group.empty("No worktrees to preview").into_any_element()
            }
            CleanupPreview::Ready {
                entries,
                page,
                scroll,
            } => {
                let shown = page_rows(*page, PREVIEW_PER_PAGE, entries.len());
                let head = table_head_look(
                    [
                        ("Worktree", None),
                        ("Reason", None),
                        ("Outcome", Some(PREVIEW_OUTCOME_WIDTH)),
                    ],
                    TableHeadLook {
                        uppercase: false,
                        tracking_em: 0.,
                        align_last_right: true,
                        ..TableHeadLook::minicode(theme)
                    },
                );
                let rows = div()
                    .id("cleanup-preview-rows")
                    .debug_selector(|| "cleanup-preview-rows".into())
                    .max_h((window.viewport_size().height - PREVIEW_CHROME_HEIGHT).max(px(28.)))
                    .overflow_y_scroll()
                    .track_scroll(scroll)
                    .children(shown.map(|index| {
                        div()
                            .id(("cleanup-entry", index))
                            .debug_selector(move || format!("cleanup-preview-row-{index}"))
                            .child(cleanup_row(&entries[index], theme).into_element(true, look))
                    }));
                group
                    .child(head)
                    .child(rows)
                    .child(
                        Pagination::new(
                            "cleanup-preview-pages",
                            *page,
                            PREVIEW_PER_PAGE,
                            entries.len(),
                            look,
                        )
                        .on_page(move |index, _, cx| {
                            let _ = owner.update(cx, |policy, cx| {
                                if let Some(CleanupPreview::Ready { page, scroll, .. }) =
                                    &mut policy.preview
                                {
                                    *page = index;
                                    scroll.set_offset(point(px(0.), px(0.)));
                                    cx.notify();
                                }
                            });
                        }),
                    )
                    .into_any_element()
            }
        };
        let owner = cx.weak_entity();
        Some(
            StepDialog::new(
                "cleanup-preview",
                "Cleanup preview",
                Vec::new(),
                0,
                DialogLook {
                    width: px(756.),
                    ..DialogLook::minicode(theme, 1.)
                },
                Modal {
                    id: "cleanup-preview".into(),
                    scrim: theme.scrim,
                    ease: minicode_theme::MOTION.ease,
                    motion: Motion::Lift,
                    blur: None,
                    phase: Phase::Entering,
                    opening: 0,
                },
                &self.preview_focus,
                move |window, cx| {
                    let _ = owner.update(cx, |policy, cx| {
                        policy.preview = None;
                        policy.work = None;
                        if let Some(focus) = policy.preview_return_focus.take() {
                            window.focus(&focus, cx);
                        }
                        cx.notify();
                    });
                },
            )
            .child(body)
            .into_any_element(),
        )
    }
}

impl Render for WorktreePolicy {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.blur.is_empty() {
            for (key, field) in &self.fields {
                let key = *key;
                self.blur.push(
                    cx.on_blur(&field.focus_handle(cx), window, move |page, _, cx| {
                        page.save_field(key, cx)
                    }),
                );
            }
        }
        let data = self.data.read(cx);
        let settings = data.values().daemon;
        let disabled = data.disabled("worktrees.branchNamingMode", cx);
        let look = super::look(cx);
        let reveal = self.reveal.clone();
        let mut branches = SettingsGroup::new(look).title("Branches").row(reveal.row(
            "worktree-naming",
            SettingsRow::new("Worktree branch naming"),
            self.select(
                "worktree-naming",
                "Worktree branch naming",
                vec![
                    (BranchNamingMode::Static, "Static prefix".into()),
                    (BranchNamingMode::Semantic, "Semantic prefix".into()),
                    (BranchNamingMode::Custom, "Custom instructions".into()),
                ],
                settings.worktrees_branch_naming_mode,
                SettingChange::WorktreesBranchNamingMode,
                cx,
            ),
            cx,
        ));
        match settings.worktrees_branch_naming_mode {
            BranchNamingMode::Static => {
                branches = branches.row(reveal.row(
                    "worktree-prefix",
                    SettingsRow::new("Branch prefix"),
                    self.input("prefix", 208., cx),
                    cx,
                ))
            }
            BranchNamingMode::Custom => {
                branches = branches.row(reveal.row(
                    "worktree-instructions",
                    SettingsRow::new("Branch naming instructions"),
                    self.input("instructions", 300., cx),
                    cx,
                ))
            }
            _ => {}
        }
        let mut cleanup = SettingsGroup::new(look)
            .title("Cleanup")
            .description(
                "Branches and session history are kept. Cleanup can delete ignored files, including .env.",
            )
            .action(
                Button::secondary("preview-configured-cleanup", "Preview cleanup")
                    .disabled(disabled || self.preview.is_some())
                    .on_click(cx.listener(|page, _, window, cx| page.preview_cleanup(window, cx))),
            );
        for (id, label, value, change) in [
            (
                "worktree-delete-session",
                "Delete worktrees with deleted sessions",
                settings.worktrees_delete_with_session,
                SettingChange::WorktreesDeleteWithSession as fn(bool) -> SettingChange,
            ),
            (
                "worktree-delete-merged",
                "Delete merged worktrees",
                settings.worktrees_delete_merged,
                SettingChange::WorktreesDeleteMerged,
            ),
        ] {
            cleanup = cleanup.row(super::toggle(
                &reveal,
                id,
                label,
                value,
                disabled,
                cx,
                move |page, on, cx| page.set(change(on), cx),
            ));
        }
        cleanup = cleanup
            .row(self.days(
                &reveal,
                "inactive",
                "Delete inactive worktrees",
                settings.worktrees_inactive_days,
                cx,
            ))
            .row(
                self.days(
                    &reveal,
                    "settled",
                    "Delete settled worktrees",
                    settings.worktrees_settled_days,
                    cx,
                )
                .description("0 days removes at the next cleanup."),
            )
            .row(super::toggle(
                &reveal,
                "worktree-unchanged",
                "Delete unchanged worktrees",
                settings.worktrees_delete_unchanged,
                disabled,
                cx,
                |page, on, cx| page.set(SettingChange::WorktreesDeleteUnchanged(on), cx),
            ))
            .row(
                reveal.row(
                    "worktree-local",
                    SettingsRow::new("Keep worktrees with local changes")
                        .description(local_warning(settings.worktrees_keep_local_changes)),
                    self.select(
                        "worktree-local",
                        "Keep worktrees with local changes",
                        vec![
                            (WorktreeKeepWhen::AnyLocalFiles, "Any local files".into()),
                            (
                                WorktreeKeepWhen::UncommittedChanges,
                                "Uncommitted changes".into(),
                            ),
                            (
                                WorktreeKeepWhen::TrackedChanges,
                                "Edited tracked files".into(),
                            ),
                        ],
                        settings.worktrees_keep_local_changes,
                        SettingChange::WorktreesKeepLocalChanges,
                        cx,
                    ),
                    cx,
                ),
            )
            .row(super::toggle(
                &reveal,
                "worktree-unpushed",
                "Keep worktrees with unpushed commits",
                settings.worktrees_keep_unpushed,
                disabled,
                cx,
                |page, on, cx| page.set(SettingChange::WorktreesKeepUnpushed(on), cx),
            ));
        div()
            .flex()
            .flex_col()
            .gap(look.group_gap)
            .children(super::state_text(&data.machine, data.loaded, cx))
            .children(
                data.refusal_of(owns)
                    .or_else(|| data.failures.get("Settings").cloned())
                    .map(|error| super::error(error, cx)),
            )
            .child(branches)
            .child(cleanup)
            .children(self.error.clone().map(|error| super::error(error, cx)))
            .children(self.render_preview(window, cx))
    }
}

const DAYS_WIDTH: f32 = 72.;
const PREVIEW_PER_PAGE: usize = 16;
const PREVIEW_OUTCOME_WIDTH: gpui::Pixels = px(112.);
const PREVIEW_CHROME_HEIGHT: gpui::Pixels = px(168.);

fn local_warning(mode: WorktreeKeepWhen) -> &'static str {
    match mode {
        WorktreeKeepWhen::AnyLocalFiles => {
            "Keeps ignored files, including .env and dependency folders."
        }
        WorktreeKeepWhen::TrackedChanges => "Deletes untracked and ignored files, including .env.",
        WorktreeKeepWhen::UncommittedChanges => {
            "Keeps edits and untracked files. Deletes ignored files, including .env."
        }
        WorktreeKeepWhen::Unknown => "Unknown local changes policy. Cleanup is blocked.",
    }
}

fn cleanup_row(entry: &CleanupEntry, theme: &minicode_theme::Theme) -> SettingsListRow {
    let name = SharedString::from(cleanup_name(&entry.path, entry.branch.as_deref()).to_owned());
    let reason = SharedString::from(entry.reason.clone());
    let outcome = SharedString::from(cleanup_outcome(&entry.outcome).to_owned());
    SettingsListRow::new()
        .density(ListDensity::CompactTable)
        .child(
            div()
                .id("worktree")
                .flex_1()
                .min_w_0()
                .pr(px(12.))
                .truncate()
                .text_step(PX_12)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text)
                .tooltip(tooltip(name.clone()))
                .child(name),
        )
        .child(
            div()
                .id("reason")
                .flex_1()
                .min_w_0()
                .pr(px(12.))
                .truncate()
                .text_step(PX_12)
                .text_color(theme.text_tertiary)
                .tooltip(tooltip(reason.clone()))
                .child(reason),
        )
        .child(
            div()
                .w(PREVIEW_OUTCOME_WIDTH)
                .flex_none()
                .text_right()
                .text_step(PX_12)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if entry.outcome == "wouldRemove" {
                    theme.needs
                } else {
                    theme.text_tertiary
                })
                .child(outcome),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::flow_tests::{Fixture, until};
    use crate::support::mock_fault::FaultControl;
    use gpui::{TestAppContext, VisualTestContext};
    use minicode_connection::minicode_protocol::worktrees::{
        WorktreesCreate, WorktreesCreateParams,
    };

    fn seed_preview(faults: &FaultControl) {
        for number in 1..=17 {
            faults.call::<WorktreesCreate>(WorktreesCreateParams {
                project_id: "project-minicode".into(),
                branch: format!("preview/worktree-{number}"),
                ..Default::default()
            });
        }
    }

    fn press(id: &str, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            let frame = minicode_ui::locator::fresh_frame(window, cx);
            let target = minicode_ui::locator::find(
                &frame,
                &minicode_ui::locator::Find::Id(id.into()),
                Some(minicode_ui::locator::Target::Press),
            )
            .expect("enabled policy control")
            .clone();
            minicode_ui::locator::press(&target, window, cx);
        });
    }

    #[gpui::test]
    fn worktree_policy_controls_save_machine_settings_and_preview_is_read_only(
        cx: &mut TestAppContext,
    ) {
        let fixture = Fixture::new(cx);
        cx.update(minicode_ui::locator::start_locating);
        let (page, cx) =
            cx.add_window_view(|_, cx| WorktreePolicy::new(fixture.machine.clone(), cx));
        cx.simulate_resize(gpui::size(px(1000.), px(900.)));
        until(cx, "machine policy arrives", |cx| {
            page.read(cx).loaded_for_capture(cx)
        });
        minicode_launch::testing::render_frame(cx);
        press("worktree-delete-merged", cx);
        until(cx, "policy save reaches the selected machine", |_| {
            fixture.calls("settings.set").iter().any(|call| {
                call["params"]["key"] == "worktrees.deleteMerged" && call["params"]["value"] == true
            })
        });
        assert!(fixture.calls("worktrees.cleanup").is_empty());
        seed_preview(&fixture.faults());
        press("preview-configured-cleanup", cx);
        until(
            cx,
            "preview results arrive",
            |cx| matches!(&page.read(cx).preview, Some(CleanupPreview::Ready { entries, .. }) if entries.len() >= 17),
        );
        minicode_launch::testing::render_frame(cx);
        assert!(cx.debug_bounds("cleanup-preview-row-0").is_some());
        assert!(cx.debug_bounds("cleanup-preview-row-15").is_some());
        assert!(cx.debug_bounds("cleanup-preview-row-16").is_none());
        cx.simulate_resize(gpui::size(px(840.), px(500.)));
        minicode_launch::testing::render_frame(cx);
        let dialog = cx.debug_bounds("cleanup-preview").expect("preview dialog");
        let rows = cx
            .debug_bounds("cleanup-preview-rows")
            .expect("preview rows");
        let pager = cx
            .debug_bounds("cleanup-preview-pages")
            .expect("preview pager");
        assert!(rows.bottom() <= pager.top() && pager.bottom() <= dialog.bottom());
        assert!(dialog.top() >= px(0.) && dialog.bottom() <= px(500.));
        press("cleanup-preview-pages-next", cx);
        assert!(
            cx.update(|_, cx| matches!(
                &page.read(cx).preview,
                Some(CleanupPreview::Ready { page: 1, .. })
            )),
            "The shared pagination opens the second page"
        );
        minicode_launch::testing::render_frame(cx);
        assert!(cx.debug_bounds("cleanup-preview-row-0").is_none());
        assert!(cx.debug_bounds("cleanup-preview-row-16").is_some());
        press("cleanup-preview-pages-previous", cx);
        assert!(cx.update(|_, cx| matches!(
            &page.read(cx).preview,
            Some(CleanupPreview::Ready { page: 0, .. })
        )));
        cx.simulate_keystrokes("escape");
        minicode_launch::testing::render_frame(cx);
        assert!(cx.debug_bounds("cleanup-preview").is_none());
        let calls = fixture.calls("worktrees.cleanup");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["params"]["apply"], false);
    }

    #[gpui::test]
    fn the_inactive_rule_is_a_switch_whose_days_appear_once_it_is_on(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        cx.update(minicode_ui::locator::start_locating);
        let (page, cx) =
            cx.add_window_view(|_, cx| WorktreePolicy::new(fixture.machine.clone(), cx));
        cx.simulate_resize(gpui::size(px(1000.), px(900.)));
        until(cx, "machine policy arrives", |cx| {
            page.read(cx).loaded_for_capture(cx)
        });
        minicode_launch::testing::render_frame(cx);
        assert!(
            cx.debug_bounds("worktree-inactive-input").is_none(),
            "an off rule shows no days"
        );
        press("worktree-inactive", cx);
        until(cx, "the switch saves the default days", |_| {
            fixture.calls("settings.set").iter().any(|call| {
                call["params"]["key"] == "worktrees.inactiveDays"
                    && call["params"]["value"] == INACTIVE_DAYS_DEFAULT
            })
        });
        until(cx, "the days input appears", |cx| {
            page.read(cx)
                .data
                .read(cx)
                .values()
                .daemon
                .worktrees_inactive_days
                .is_some()
        });
        minicode_launch::testing::render_frame(cx);
        let input = cx
            .debug_bounds("worktree-inactive-input")
            .expect("the days input of an on rule");
        assert_eq!(input.size.height, px(28.));
        page.update(cx, |page, cx| {
            page.fields["inactive"].update(cx, |field, cx| field.set_text("0", cx));
            page.dirty.insert("inactive");
            page.save_field("inactive", cx);
            assert_eq!(
                page.error.as_deref(),
                Some("Enter 1–3650 whole days; asked for 0.")
            );
        });
    }

    #[test]
    #[ignore = "off-screen Metal captures with a synthetic mock host; WORKTREE_CAPTURE_OUT names the output directory"]
    #[cfg(target_os = "macos")]
    fn capture_worktree_policy_states() {
        use minicode_connection::link::ConnectInfo;
        use minicode_connection::machines::Machines;
        use minicode_launch::{Action, headless::Capture};
        use minicode_ui::locator::Find;
        use std::cell::RefCell;
        use std::rc::Rc;
        use std::sync::Arc;
        let out = std::path::PathBuf::from(
            std::env::var("WORKTREE_CAPTURE_OUT").expect("isolated capture output"),
        );
        std::fs::create_dir_all(&out).expect("capture directory");
        let server = crate::support::serve("demo");
        let root = tempfile::tempdir().expect("synthetic settings");
        let runtime = minicode_connection::runtime().expect("mock runtime");
        seed_preview(&FaultControl::open(runtime.handle(), &server));
        let mut capture = Capture::new(minicode_ui::IconAssets);
        capture
            .app()
            .update(|cx| crate::settings::runtime::init(root.path(), cx));
        let view = Rc::new(RefCell::new(None));
        let staged = view.clone();
        let handle = runtime.handle().clone();
        let source = Arc::new(ConnectInfo {
            url: server.url.clone(),
            ticket: server.ticket.clone(),
        });
        capture.open(gpui::WindowAppearance::Dark, move |_, cx| {
            let machines = cx.new(|_| Machines::new(handle, crate::app::client_options()));
            let machine = Machine::local(machines, source, cx);
            *staged.borrow_mut() = Some(cx.entity());
            WorktreePolicy::new(machine, cx)
        });
        let page: Entity<WorktreePolicy> = view.borrow().as_ref().expect("capture view").clone();
        capture
            .until("worktree settings", |app| {
                app.update(|cx| page.read(cx).loaded_for_capture(cx))
            })
            .expect("settings loaded");
        capture.settle("worktree-default");
        capture.save_png(&out.join("default.png"));
        capture
            .replay(
                "worktree-custom",
                vec![
                    Action::Click(Find::Id("worktree-naming".into())),
                    Action::Click(Find::Label("Custom instructions".into())),
                ],
            )
            .expect("custom naming opens");
        capture
            .until("custom naming", |app| {
                app.update(|cx| {
                    page.read(cx)
                        .data
                        .read(cx)
                        .values()
                        .daemon
                        .worktrees_branch_naming_mode
                        == BranchNamingMode::Custom
                })
            })
            .expect("custom saved");
        capture.settle("worktree-custom");
        capture.save_png(&out.join("custom.png"));
        capture.save_locators(&out.join("custom-locators.json"));
        capture
            .replay(
                "cleanup-preview",
                vec![
                    Action::Click(Find::Id("preview-configured-cleanup".into())),
                    Action::Wait(Find::Id("cleanup-preview-pages-next".into())),
                ],
            )
            .expect("cleanup preview opens with pagination");
        capture.settle("cleanup-preview");
        capture.save_png(&out.join("cleanup-preview.png"));
    }
}
