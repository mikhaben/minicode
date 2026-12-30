use gpui::{
    AnyElement, App, Context, Entity, Focusable, IntoElement, Render, WeakEntity, Window, div,
    prelude::*, px,
};
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::{HarnessId, settings::*};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::controls::{SettingsGroup, SettingsLook, SettingsRow, Toggle, ToggleLook};
use minicode_ui::icon::HugeIcon;
use minicode_ui::menu::{ActionMenu, MenuEntry, MenuItem};
use minicode_ui::modal::{Modal, Motion, Phase};
use minicode_ui::popover::Anchor;
use minicode_ui::step_dialog::{DialogLook, StepDialog};
use minicode_ui::{Button, IconButton, theme};

use super::{CliInspectionIssue, ProvidersPage, Updates};
use crate::machine::Machine;
use minicode_ui::type_scale::{PX_12, PX_13, PX_14, TypeScaled};

#[cfg(all(test, target_os = "macos"))]
#[path = "card_captures.rs"]
mod card_captures;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PathTarget {
    Cli,
    Folder,
}

pub struct ProvidersOverview {
    pub(super) cards: Vec<Entity<ProvidersPage>>,
    pub(in crate::settings) reveal: crate::settings::search::Reveal,
}

impl ProvidersOverview {
    pub fn new(machine: Machine, cx: &mut Context<Self>) -> Self {
        Self {
            cards: minicode_app_client::rules::models::HARNESSES
                .into_iter()
                .map(|id| cx.new(|cx| ProvidersPage::new(machine.clone(), HarnessId::new(id), cx)))
                .collect(),
            reveal: Default::default(),
        }
    }
}

impl Render for ProvidersOverview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .text_color(theme(cx).text)
            .child(
                div()
                    .mt_3()
                    .text_step(PX_13)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Agent CLIs"),
            )
            .child(
                self.reveal.control(
                    "agent-clis",
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(14.))
                        .children(self.cards.iter().cloned()),
                    cx,
                ),
            )
            .child(self.cards[2].read(cx).render_advanced(
                self.cards[2].downgrade(),
                &self.reveal,
                cx,
            ))
    }
}

pub(super) fn folder_changeable(harness: HarnessId) -> bool {
    harness != HarnessId::new("opencode")
}

impl ProvidersPage {
    fn render_advanced(
        &self,
        owner: WeakEntity<Self>,
        reveal: &crate::settings::search::Reveal,
        cx: &App,
    ) -> AnyElement {
        let look = *theme(cx);
        let values = self.settings.values().daemon;

        let weak = owner.clone();
        let hooks = Toggle::new(
            "claude-hooks",
            "Claude Code hooks",
            self.toggled("claude-hooks", values.providers_claude_hooks),
            ToggleLook::minicode(&look),
        )
        .disabled(self.busy || !self.writable(cx))
        .pending(self.toggles.contains_key("claude-hooks"))
        .on_change(crate::settings::with_switch_sound(move |on, _, cx| {
            let _ = weak.update(cx, |page, cx| {
                page.toggle(
                    "claude-hooks",
                    on,
                    SettingKey::ProvidersClaudeHooks,
                    on.into(),
                    cx,
                )
            });
        }));
        let weak = owner;
        let agents = Toggle::new(
            "builtin-subagents",
            "Disable built-in subagents",
            self.toggled("builtin-subagents", values.agents_disable_builtin_subagents),
            ToggleLook::minicode(&look),
        )
        .disabled(self.busy || !self.writable(cx))
        .pending(self.toggles.contains_key("builtin-subagents"))
        .on_change(crate::settings::with_switch_sound(move |on, _, cx| {
            let _ = weak.update(cx, |page, cx| {
                page.toggle(
                    "builtin-subagents",
                    on,
                    SettingKey::AgentsDisableBuiltinSubagents,
                    on.into(),
                    cx,
                )
            });
        }));
        div()
            .mt_8()
            .child(
                SettingsGroup::new(SettingsLook::minicode(&look))
                    .title("Advanced")
                    .row(reveal.row(
                        "claude-hooks",
                        SettingsRow::new("Claude Code hooks"),
                        hooks,
                        cx,
                    ))
                    .row(reveal.row(
                        "disable-builtin-subagents",
                        SettingsRow::new("Disable built-in subagents"),
                        agents,
                        cx,
                    )),
            )
            .into_any_element()
    }
    fn path_actions(&self, target: PathTarget, cx: &Context<Self>) -> AnyElement {
        let index = usize::from(target == PathTarget::Folder);
        let values = self.settings.values().daemon;
        let path = if target == PathTarget::Cli {
            self.binary.as_ref().map(|binary| binary.path.clone())
        } else {
            self.binary
                .as_ref()
                .and_then(|binary| binary.data_folder.clone())
                .or_else(|| values.providers_data_folders.get(&self.harness).cloned())
                .or_else(|| self.default_folder())
        };
        let menu = (self.menu == Some(target)).then(|| {
            let weak = cx.weak_entity();
            let mut menu = ActionMenu::new(
                format!("provider-path-menu-{index}"),
                Anchor::Slot(self.menu_anchor[index].clone()),
                "Path actions",
                move |_, _, cx| {
                    let _ = weak.update(cx, |page, cx| {
                        page.menu = None;
                        cx.notify();
                    });
                },
            );
            let weak = cx.weak_entity();
            let missing = path.is_none();
            let reveal = path.clone();
            menu = menu.entry(
                MenuItem::new("Copy path", move |_, cx| {
                    if let Some(path) = &path {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(path.clone()));
                    }
                    let _ = weak.update(cx, |page, cx| {
                        page.menu = None;
                        cx.notify();
                    });
                })
                .icon(HugeIcon::Copy)
                .disabled(missing),
            );
            if self.machine.id == MachineId::local() {
                menu = menu.entry(
                    MenuItem::new(
                        if cfg!(target_os = "macos") {
                            "Reveal in Finder"
                        } else {
                            "Reveal in File Manager"
                        },
                        move |_, cx| {
                            if let Some(path) = &reveal {
                                cx.reveal_path(std::path::Path::new(path));
                            }
                        },
                    )
                    .icon(HugeIcon::ExternalLink)
                    .disabled(missing),
                );
            }
            if target == PathTarget::Cli || folder_changeable(self.harness) {
                let weak = cx.weak_entity();
                menu = menu.entry(MenuEntry::Separator).entry(
                    MenuItem::new("Change path…", move |window, cx| {
                        let _ = weak.update(cx, |page, cx| page.open_path(target, window, cx));
                    })
                    .icon(HugeIcon::FolderOpen),
                );
                let configured = if target == PathTarget::Cli {
                    values.providers_binary_paths.contains_key(&self.harness)
                } else {
                    values.providers_data_folders.contains_key(&self.harness)
                };
                if configured {
                    let weak = cx.weak_entity();
                    menu = menu.entry(
                        MenuItem::new(
                            if target == PathTarget::Cli {
                                "Reset to auto-detected"
                            } else {
                                "Reset to default folder"
                            },
                            move |_, cx| {
                                let _ = weak.update(cx, |page, cx| {
                                    page.menu = None;
                                    match target {
                                        PathTarget::Cli => {
                                            page.path
                                                .update(cx, |field, cx| field.set_text("", cx));
                                            page.save_path(cx);
                                        }
                                        PathTarget::Folder => {
                                            page.folder
                                                .update(cx, |field, cx| field.set_text("", cx));
                                            page.save_folder(cx);
                                        }
                                    }
                                });
                            },
                        )
                        .icon(HugeIcon::RotateCw),
                    );
                }
            }
            menu
        });
        div()
            .relative()
            .child(self.menu_anchor[index].probe())
            .child(
                IconButton::new(
                    format!("provider-path-actions-{index}"),
                    HugeIcon::MoreHorizontal,
                    px(14.),
                    format!(
                        "{} {}",
                        minicode_app_client::rules::labels::harness_title(&self.harness)
                            .unwrap_or(self.harness.as_str()),
                        if target == PathTarget::Cli {
                            "CLI path"
                        } else {
                            "data folder"
                        },
                    ),
                )
                .disabled(self.busy || !self.writable(cx))
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.menu = (page.menu != Some(target)).then_some(target);
                    cx.notify();
                })),
            )
            .children(menu)
            .into_any_element()
    }

    pub(super) fn open_path(
        &mut self,
        target: PathTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.fill_paths(cx);
        self.menu = None;
        self.dialog = Some(target);
        self.error = None;
        let field = if target == PathTarget::Cli {
            &self.path
        } else {
            &self.folder
        };
        window.focus(&field.focus_handle(cx), cx);
        cx.notify();
    }

    pub(super) fn toggled(&self, id: &str, saved: bool) -> bool {
        self.toggles.get(id).map_or(saved, |(on, _)| *on)
    }

    pub(super) fn toggle(
        &mut self,
        id: &'static str,
        on: bool,
        key: SettingKey,
        value: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        if self.toggles.contains_key(id) || !self.writable(cx) {
            return;
        }
        let request = self
            .machine
            .request::<SettingsSet>(SettingsSetParams { key, value }, cx);
        let task = cx.spawn(async move |page, cx| {
            let result = request.await;
            let _ = page.update(cx, |page, cx| {
                match result {
                    Ok(saved) => {
                        page.settings.accept(saved.saved, saved.revision);
                        page.error = None;
                    }
                    Err(error) => page.error = Some(error.to_string()),
                }
                page.toggles.remove(id);
                cx.notify();
            });
        });
        self.toggles.insert(id, (on, task));
        cx.notify();
    }

    pub(super) fn setting(
        &mut self,
        key: SettingKey,
        value: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        if self.busy || !self.writable(cx) {
            return;
        }
        self.busy = true;
        self.sync_disabled(cx);
        let recheck = key == SettingKey::ProvidersBinaryPaths;
        let request = self
            .machine
            .request::<SettingsSet>(SettingsSetParams { key, value }, cx);
        self.work = Some(cx.spawn(async move |page, cx| {
            let result = request.await;
            let _ = page.update(cx, |page, cx| {
                page.busy = false;
                page.sync_disabled(cx);
                match result {
                    Ok(saved) => {
                        page.settings.accept(saved.saved, saved.revision);
                        page.error = None;
                        if recheck {
                            page.dialog = None;
                            page.inspect(None, cx);
                        }
                    }
                    Err(error) => page.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn browse(&mut self, target: PathTarget, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: target == PathTarget::Cli,
            directories: target == PathTarget::Folder,
            multiple: false,
            prompt: Some(
                if target == PathTarget::Cli {
                    "Choose executable"
                } else {
                    "Choose data folder"
                }
                .into(),
            ),
        });
        self.work = Some(cx.spawn(async move |page, cx| {
            let result = picked.await;
            let _ = page.update(cx, |page, cx| {
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.first() {
                            let field = if target == PathTarget::Cli {
                                &page.path
                            } else {
                                &page.folder
                            };
                            field.update(cx, |field, cx| {
                                field.set_text(path.to_string_lossy().into_owned(), cx)
                            });
                            page.error = None;
                        }
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => page.error = Some(error.to_string()),
                    Err(error) => page.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn render_card(&self, cx: &Context<Self>) -> AnyElement {
        let look = *theme(cx);
        let values = self.settings.values().daemon;
        let title = minicode_app_client::rules::labels::harness_title(&self.harness)
            .unwrap_or(self.harness.as_str());
        let probe_problem = self.binary.as_ref().and_then(|binary| {
            minicode_app_client::rules::accounts::cli_path_problem(self.harness.as_str(), binary)
        });
        let cli_value = match &self.binary {
            Some(binary) => div()
                .truncate()
                .text_step(PX_12.em(11.5 / 12.))
                .font_family(minicode_ui::font::mono_family(cx))
                .text_color(look.text_tertiary)
                .child(minicode_display::paths::pretty_cwd(&binary.path)),
            None if self.busy => div().text_color(look.text_tertiary).child("Checking…"),
            None => {
                let (status, color) = match &self.cli_issue {
                    Some(CliInspectionIssue::Missing) => ("Not installed", look.text_secondary),
                    Some(CliInspectionIssue::Permission(_)) => ("Access denied", look.failed),
                    Some(CliInspectionIssue::InvalidBinary(_))
                        if values.providers_binary_paths.contains_key(&self.harness) =>
                    {
                        ("Invalid path", look.failed)
                    }
                    Some(_) => ("Couldn’t check", look.failed),
                    None => ("Unavailable", look.text_tertiary),
                };
                div().text_color(color).child(status)
            }
        };
        let install = matches!(self.cli_issue, Some(CliInspectionIssue::Missing))
            .then(|| super::chrome::installation_guide(self.harness.as_str()))
            .flatten();
        let cli_available = self.binary.is_some() && probe_problem.is_none();
        let cli_problem = self
            .cli_issue
            .as_ref()
            .and_then(CliInspectionIssue::message)
            .map(str::to_owned)
            .or(probe_problem);
        let folder = self
            .binary
            .as_ref()
            .and_then(|binary| binary.data_folder.clone())
            .or_else(|| values.providers_data_folders.get(&self.harness).cloned())
            .or_else(|| self.default_folder());
        let weak = cx.weak_entity();
        let picker = Toggle::new(
            "cli-in-picker",
            format!("Show {title} in the model picker"),
            self.toggled(
                "cli-in-picker",
                !values.models_picker_hidden.contains(&self.harness),
            ),
            ToggleLook::minicode(&look),
        )
        .disabled(self.busy || !self.writable(cx))
        .pending(self.toggles.contains_key("cli-in-picker"))
        .on_change(crate::settings::with_switch_sound(move |visible, _, cx| {
            let _ = weak.update(cx, |page, cx| {
                let mut hidden = page.settings.values().daemon.models_picker_hidden;
                hidden.retain(|harness| *harness != page.harness);
                if !visible {
                    hidden.push(page.harness);
                }
                page.toggle(
                    "cli-in-picker",
                    visible,
                    SettingKey::ModelsPickerHidden,
                    serde_json::to_value(hidden).expect("hidden harnesses serialize"),
                    cx,
                );
            });
        }));
        let card = div()
            .id(format!("provider-card-{}", self.harness.as_str()))
            .border_1()
            .border_color(look.stroke_control)
            .rounded(RADIUS_DESKTOP.lg)
            .bg(look.fill_subtle)
            .overflow_hidden()
            .child(
                super::chrome::header(self.harness.as_str(), &look)
                    .child(super::chrome::logo(self.harness.as_str(), &look))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_step(PX_14.em(14.5 / 14.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .letter_spacing(PX_14.em(14.5 / 14.).tracking(-0.005))
                            .child(title.to_owned()),
                    )
                    .when(cli_available, |header| {
                        header.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_step(PX_12)
                                .text_color(look.text_tertiary)
                                .child("Show in picker")
                                .child(picker),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_h(px(44.))
                    .mx_4()
                    .mt(px(6.))
                    .child(
                        div()
                            .flex_none()
                            .w(px(64.))
                            .text_color(look.text_tertiary)
                            .child("CLI"),
                    )
                    .child(minicode_ui::icon::Icon::new(
                        HugeIcon::Terminal,
                        px(14.),
                        look.text_tertiary,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .when(install.is_some(), |content| {
                                content.flex().flex_wrap().items_center()
                            })
                            .child(cli_value.min_w_0())
                            .children(install),
                    )
                    .children(
                        cli_available
                            .then(|| Updates::control(&self.updates, self.harness, cx))
                            .flatten(),
                    )
                    .child(
                        div()
                            .flex_none()
                            .child(self.path_actions(PathTarget::Cli, cx)),
                    ),
            )
            .children(
                cli_problem.map(|error| div().mx_4().mb_3().text_color(look.failed).child(error)),
            )
            .children(self.updates.read(cx).problem(self.harness).map(|error| {
                div()
                    .id(format!("update-cli-error-{}", self.harness.as_str()))
                    .role(gpui::Role::Alert)
                    .mx_4()
                    .mb_3()
                    .text_color(look.failed)
                    .child(error.to_owned())
            }))
            .children(folder.map(|folder| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_h(px(44.))
                    .mx_4()
                    .mb(px(10.))
                    .border_t_1()
                    .border_color(look.stroke_separator)
                    .child(
                        div()
                            .flex_none()
                            .w(px(64.))
                            .text_color(look.text_tertiary)
                            .child("Folder"),
                    )
                    .child(minicode_ui::icon::Icon::new(
                        HugeIcon::Folder,
                        px(14.),
                        look.text_tertiary,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_step(PX_12.em(11.5 / 12.))
                            .text_color(look.text_tertiary)
                            .font_family(minicode_ui::font::mono_family(cx))
                            .child(minicode_display::paths::pretty_cwd(&folder)),
                    )
                    .child(self.path_actions(PathTarget::Folder, cx))
            }))
            .children(
                self.error
                    .clone()
                    .filter(|_| self.dialog.is_none())
                    .map(|error| div().mx_4().mb_3().text_color(look.failed).child(error)),
            );
        let dialog = self.dialog.map(|target| {
            let field = if target == PathTarget::Cli {
                &self.path
            } else {
                &self.folder
            };
            let weak = cx.weak_entity();
            let mut dialog_look = DialogLook::minicode(&look, 0.85);
            dialog_look.width = px(420.);
            dialog_look.top = Some(DialogLook::STEP_FLOW_TOP);
            StepDialog::new(
                "provider-path",
                format!(
                    "{title} {}",
                    if target == PathTarget::Cli {
                        "CLI"
                    } else {
                        "folder"
                    }
                ),
                Vec::new(),
                0,
                dialog_look,
                Modal {
                    id: "provider-path".into(),
                    scrim: look.scrim,
                    ease: minicode_theme::MOTION.ease,
                    blur: None,
                    motion: Motion::Lift,
                    phase: Phase::Entering,
                    opening: 0,
                },
                &self.dialog_focus,
                move |_, cx| {
                    let _ = weak.update(cx, |page, cx| {
                        if !page.busy {
                            page.dialog = None;
                            cx.notify();
                        }
                    });
                },
            )
            .child(div().flex().gap_2().child(field.clone()).when(
                self.machine.id == MachineId::local(),
                |row| {
                    row.child(
                        Button::secondary("browse-provider-path", "Browse…")
                            .disabled(self.busy)
                            .on_click(cx.listener(move |page, _, _, cx| page.browse(target, cx))),
                    )
                },
            ))
            .children(
                self.error
                    .clone()
                    .map(|error| div().text_color(look.failed).child(error)),
            )
            .children(
                self.binary
                    .as_ref()
                    .filter(|_| target == PathTarget::Cli && self.error.is_none() && !self.busy)
                    .filter(|binary| {
                        minicode_app_client::rules::accounts::cli_path_problem(
                            self.harness.as_str(),
                            binary,
                        )
                        .is_none()
                    })
                    .and_then(|binary| binary.version.clone())
                    .map(|version| {
                        div()
                            .mt(px(-6.))
                            .text_step(PX_12)
                            .text_color(look.text_tertiary)
                            .child(version)
                    }),
            )
            .back(
                Button::ghost("cancel-provider-path", "Cancel")
                    .disabled(self.busy)
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.dialog = None;
                        cx.notify();
                    })),
            )
            .next(
                Button::primary(
                    "save-provider-path",
                    if self.busy { "Checking…" } else { "Save" },
                )
                .disabled(self.busy || !self.writable(cx) || self.error.is_some())
                .on_click(cx.listener(|page, _, _, cx| page.submit_dialog(cx))),
            )
        });
        div()
            .text_step(PX_12)
            .text_color(look.text)
            .child(card)
            .children(dialog)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui::AppContext;
    #[gpui::test]
    fn the_provider_modal_lift_settles_and_restarts(cx: &mut gpui::TestAppContext) {
        let fixture = crate::settings::flow_tests::offline(cx);
        let page = cx.new(|cx| {
            super::ProvidersPage::new(
                fixture.machine.clone(),
                minicode_connection::minicode_protocol::HarnessId::new("codex"),
                cx,
            )
        });
        page.update(cx, |page, cx| {
            page.dialog = Some(super::PathTarget::Cli);
            cx.notify();
        });
        crate::objective_editor::tests::assert_owner_lift(page, "provider-path", 0.85, cx);
    }

    #[gpui::test]
    fn resetting_a_cli_path_clears_the_override_even_when_auto_detection_fails(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::settings::flow_tests::{Fixture, until};
        use gpui::AppContext;
        use minicode_connection::minicode_protocol::HarnessId;
        let fixture = Fixture::new(cx);
        let page = cx.new(|cx| {
            super::ProvidersPage::new(fixture.machine.clone(), HarnessId::new("codex"), cx)
        });
        until(cx, "provider state loaded", |cx| {
            page.read(cx).loaded && !page.read(cx).busy
        });
        page.update(cx, |page, cx| {
            page.path
                .update(cx, |field, cx| field.set_text("/synthetic/bin/codex", cx));
            page.save_path(cx);
        });
        until(cx, "override saved", |cx| !page.read(cx).busy);
        assert!(page.read_with(cx, |page, _| {
            page.settings
                .values()
                .daemon
                .providers_binary_paths
                .contains_key(&HarnessId::new("codex"))
        }));
        fixture.faults().send(serde_json::json!({"action":"fail","method":"providers.inspect","match":{"provider":"codex"},"error":{"code":"unavailable","message":"Auto-detected CLI is missing","uncertain":false,"retryable":false}}));
        page.update(cx, |page, cx| {
            page.path.update(cx, |field, cx| field.set_text("", cx));
            page.save_path(cx);
        });
        until(cx, "override reset completes", |cx| !page.read(cx).busy);
        assert!(
            !page.read_with(cx, |page, _| page
                .settings
                .values()
                .daemon
                .providers_binary_paths
                .contains_key(&HarnessId::new("codex"))),
            "Reset must not require the missing auto-detected executable"
        );
    }

    #[gpui::test]
    fn disconnected_providers_keep_their_paths_refuse_edits_and_reload_settings(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::settings::flow_tests::{Fixture, until};
        use gpui::AppContext;
        use minicode_connection::minicode_protocol::{
            HarnessId,
            settings::{SettingKey, SettingsSet, SettingsSetParams},
        };
        let fixture = Fixture::new(cx);
        let page = cx.new(|cx| {
            super::ProvidersPage::new(fixture.machine.clone(), HarnessId::new("codex"), cx)
        });
        until(cx, "provider state loaded", |cx| {
            page.read(cx).loaded && !page.read(cx).busy
        });
        let path = page.read_with(cx, |page, _| {
            page.binary.as_ref().expect("mock binary").path.clone()
        });
        let faults = fixture.faults();
        faults.drop_link();
        until(cx, "providers become read only", |cx| !page.read(cx).online);
        fixture
            .sent
            .frames
            .lock()
            .expect("observed commands")
            .clear();
        page.update(cx, |page, cx| {
            assert_eq!(page.binary.as_ref().expect("cached mock binary").path, path);
            page.setting(
                SettingKey::ModelsPickerHidden,
                serde_json::json!(["codex"]),
                cx,
            );
        });
        assert!(fixture.calls("settings.set").is_empty());
        faults.call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::ModelsPickerHidden,
            value: serde_json::json!(["codex"]),
        });
        faults.release_link();
        until(cx, "provider settings reopen", |cx| {
            page.read(cx)
                .settings
                .values()
                .daemon
                .models_picker_hidden
                .contains(&HarnessId::new("codex"))
        });
    }

    #[test]
    fn codex_data_folder_can_change_but_opencode_is_fixed() {
        assert!(super::folder_changeable(
            minicode_connection::minicode_protocol::HarnessId::new("codex")
        ));
        assert!(!super::folder_changeable(
            minicode_connection::minicode_protocol::HarnessId::new("opencode")
        ));
    }

    #[gpui::test]
    fn an_invalid_executable_is_not_saved_and_a_valid_path_updates_the_card(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::settings::flow_tests::{Fixture, until};
        use gpui::AppContext;
        let fixture = Fixture::new(cx);
        let page = cx.new(|cx| {
            super::ProvidersPage::new(
                fixture.machine.clone(),
                minicode_connection::minicode_protocol::HarnessId::new("codex"),
                cx,
            )
        });
        until(cx, "provider state loaded", |cx| {
            let page = page.read(cx);
            page.loaded && !page.busy
        });
        page.update(cx, |page, cx| {
            page.path.update(cx, |field, cx| {
                field.set_text("not-an-absolute-executable", cx)
            });
            page.save_path(cx);
        });
        until(cx, "invalid executable check rejected", |cx| {
            !page.read(cx).busy
        });
        assert!(
            fixture.calls("settings.set").is_empty(),
            "the invalid path must not reach storage"
        );
        assert!(page.read_with(cx, |page, _| page.error.is_some()));
        page.update(cx, |page, cx| {
            page.path
                .update(cx, |field, cx| field.set_text("/synthetic/bin/codex", cx));
            page.save_path(cx);
        });
        until(cx, "valid executable saved", |cx| !page.read(cx).busy);
        page.read_with(cx, |page, _| {
            assert!(page.error.is_none(), "{:?}", page.error);
            assert_eq!(
                page.binary.as_ref().expect("checked binary").path,
                "/synthetic/bin/codex"
            );
            assert_eq!(
                page.settings
                    .values()
                    .daemon
                    .providers_binary_paths
                    .get(&minicode_connection::minicode_protocol::HarnessId::new(
                        "codex"
                    ))
                    .map(String::as_str),
                Some("/synthetic/bin/codex")
            );
        });
        assert_eq!(fixture.calls("settings.set").len(), 1);
    }
}
