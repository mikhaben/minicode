use super::*;
use minicode_ui::row_fill::{ROW_FILL_GROUP, row_fill};
use minicode_ui::type_scale::TypeScaled;

impl ChangesPanel {
    fn header(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.busy.is_some();
        let pulling = self.busy.as_deref() == Some("pull");
        let branch = self.index.as_ref().and_then(|index| {
            index
                .branch
                .clone()
                .map(|branch| (branch, index.sync.ahead, index.sync.behind))
        });
        let menu_open = self.menu == Some(MenuKind::Branch);
        let counts = |count: u64, arrow: &str| {
            (count > 0).then(|| {
                div()
                    .flex_none()
                    .text_color(theme.text_faint)
                    .child(format!("{arrow}{count}"))
            })
        };
        div()
            .debug_selector(|| "changes-header".into())
            .flex()
            .flex_none()
            .h(px(HEADER_HEIGHT))
            .items_center()
            .gap(px(BOX_PAD))
            .px(px(PAD_X))
            .border_b_1()
            .border_color(theme.stroke_separator)
            .child(
                div()
                    .text_step(HEADER_TEXT)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child("Changes"),
            )
            .children(self.status.clone().map(|status| {
                div()
                    .text_step(SMALL_TEXT)
                    .text_color(theme.text_tertiary)
                    .child(status)
            }))
            .child(div().flex_1())
            .children(branch.map(|(branch, ahead, behind)| {
                let hover_fill = theme.fill_control;
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(px(4.))
                            .text_step(SMALL_TEXT)
                            .text_color(theme.text_tertiary)
                            .child(
                                Icon::new(HugeIcon::GitBranch, px(SMALL_ICON), theme.text_tertiary)
                                    .stroke(STROKE),
                            )
                            .child(div().min_w_0().truncate().child(branch))
                            .children(counts(ahead, "↑"))
                            .children(counts(behind, "↓")),
                    )
                    .child(
                        div()
                            .id("changes-branch-actions")
                            .named(gpui::Role::Button, "Branch actions")
                            .when(!busy, |button| button.reachable(minicode_outline(theme)))
                            .relative()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(ICON_BUTTON))
                            .rounded(RADIUS_DESKTOP.sm)
                            .text_color(theme.text_tertiary)
                            .tooltip(tooltip("Branch actions"))
                            .when(menu_open, |button| button.bg(hover_fill))
                            .when(busy, |button| button.opacity(DISABLED))
                            .when(!busy, |button| {
                                button.hover(move |style| style.bg(hover_fill)).on_click(
                                    cx.listener(|panel, _, _, cx| {
                                        panel.toggle_menu(MenuKind::Branch, cx)
                                    }),
                                )
                            })
                            .child(self.branch_anchor.probe())
                            .child(if pulling {
                                spinner("changes-pulling", ICON, theme.text_tertiary)
                            } else {
                                Icon::new(
                                    HugeIcon::MoreHorizontal,
                                    px(TYPE_ICON),
                                    if menu_open {
                                        theme.text
                                    } else {
                                        theme.text_tertiary
                                    },
                                )
                                .stroke(BOLD_STROKE)
                                .into_any_element()
                            }),
                    )
            }))
            .into_any_element()
    }

    fn commit_box(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let gate = self.gate(cx);
        let can_commit = gate.can_commit();
        let can_open_menu = gate.can_open_menu();
        let generating = self.busy.as_deref() == Some("generate");
        let can_generate = generating || gate.can_generate();
        let menu_open = self.menu == Some(MenuKind::Commit);
        let (fill, ink) = if can_commit {
            (theme.accent, theme.on_accent)
        } else {
            (theme.accent_off, theme.on_accent_off)
        };
        let chevron_hover = if can_commit {
            theme.accent_hover
        } else {
            theme.accent
        };
        let chevron_hover_ink = theme.on_accent;
        let generate_hover = theme.fill_strong;
        let generate_title = if generating {
            "Cancel commit message generation"
        } else {
            "Generate commit message"
        };
        let field = div()
            .relative()
            .rounded(RADIUS_DESKTOP.sm)
            .bg(theme.fill_control)
            .py(px(FIELD_PAD_Y))
            .pl(px(BOX_PAD))
            .pr(px(FIELD_PAD_RIGHT))
            .text_step(NAME_TEXT)
            .line_height(px(FIELD_LINE))
            .text_color(theme.text)
            .when(self.busy.is_some(), |field| field.opacity(DISABLED))
            .child(self.message.clone())
            .child(
                div()
                    .id("changes-generate")
                    .named(gpui::Role::Button, generate_title)
                    .when(can_generate, |button| {
                        button.reachable(minicode_outline(theme))
                    })
                    .group("changes-generate")
                    .absolute()
                    .top(px(4.))
                    .right(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(ICON_BUTTON))
                    .rounded(RADIUS_DESKTOP.sm)
                    .bg(theme.fill_control)
                    .tooltip(tooltip(generate_title))
                    .when(!can_generate, |button| button.opacity(DISABLED))
                    .when(can_generate, |button| {
                        button
                            .hover(move |style| style.bg(generate_hover))
                            .on_click(
                                cx.listener(|panel, _, window, cx| panel.generate(window, cx)),
                            )
                    })
                    .child(if generating {
                        div()
                            .child(
                                div()
                                    .group_hover("changes-generate", |style| style.invisible())
                                    .child(spinner("changes-generating", ICON, theme.text)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .invisible()
                                    .group_hover("changes-generate", |style| style.visible())
                                    .child(
                                        Icon::new(HugeIcon::X, px(ICON), theme.text).stroke(STROKE),
                                    ),
                            )
                            .relative()
                            .into_any_element()
                    } else {
                        Icon::new(HugeIcon::WandSparkles, px(SMALL_ICON), theme.text)
                            .stroke(1.)
                            .into_any_element()
                    }),
            );
        let commit = div()
            .id("changes-commit")
            .named(gpui::Role::Button, "Commit")
            .when(can_commit, |button| {
                button.reachable(minicode_outline(theme))
            })
            .flex()
            .flex_1()
            .min_w_0()
            .h(px(ROW))
            .items_center()
            .justify_center()
            .gap(px(STACK_GAP))
            .rounded_l(RADIUS_DESKTOP.sm)
            .bg(fill)
            .text_color(ink)
            .text_step(HEADER_TEXT)
            .font_weight(FontWeight::MEDIUM)
            .when(can_commit, |button| {
                button.on_click(
                    cx.listener(|panel, _, window, cx| panel.commit(false, false, window, cx)),
                )
            })
            .child(Icon::new(HugeIcon::Check, px(ICON), ink).stroke(BOLD_STROKE))
            .child(if self.amend.is_some() {
                "Amend commit"
            } else {
                "Commit"
            });
        let options = div()
            .id("changes-commit-options")
            .named(gpui::Role::Button, "Commit options")
            .when(can_open_menu, |button| {
                button.reachable(minicode_outline(theme))
            })
            .group("changes-commit-options")
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(ROW))
            .rounded_r(RADIUS_DESKTOP.sm)
            .border_l_1()
            .border_color(theme.on_accent.opacity(SPLIT_LINE))
            .bg(if menu_open { theme.accent } else { fill })
            .tooltip(tooltip("Commit options"))
            .when(can_open_menu, |button| {
                button.hover(move |style| style.bg(chevron_hover)).on_click(
                    cx.listener(|panel, _, _, cx| panel.toggle_menu(MenuKind::Commit, cx)),
                )
            })
            .child(self.commit_anchor.probe())
            .child(
                Icon::new(
                    HugeIcon::ChevronDown,
                    px(ICON),
                    if menu_open { theme.on_accent } else { ink },
                )
                .stroke(BOLD_STROKE)
                .when(can_open_menu, |icon| {
                    icon.group_hover_color("changes-commit-options", chevron_hover_ink)
                }),
            );
        div()
            .debug_selector(|| "changes-commit-box".into())
            .flex_none()
            .p(px(BOX_PAD))
            .border_b_1()
            .border_color(theme.stroke_separator)
            .child(div().pb(px(STACK_GAP)).child(field))
            .child(div().mt(px(STACK_GAP)).flex().child(commit).child(options))
            .children(self.sync_actions(theme, cx))
            .into_any_element()
    }

    fn sync_actions(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let index = self.index.as_ref()?;
        let gate = self.gate(cx);
        if !gate.shows_sync_actions() {
            return None;
        }
        let busy = self.busy.is_some();
        let syncing = self.busy.as_deref() == Some("sync");
        let can_publish = gate.can_publish();
        let title = sync_title(index, syncing, can_publish);
        let mut buttons: Vec<AnyElement> = Vec::new();
        if can_publish {
            buttons.push(
                secondary_button("changes-publish", "Publish branch", title, busy, theme)
                    .when(!busy, |button| {
                        button.on_click(cx.listener(|panel, _, window, cx| panel.sync(window, cx)))
                    })
                    .child(if syncing {
                        spinner("changes-syncing", ICON, theme.text)
                    } else {
                        Icon::new(HugeIcon::CloudUpload, px(ICON), theme.text)
                            .stroke(STROKE)
                            .into_any_element()
                    })
                    .child(div().min_w_0().truncate().child("Publish branch"))
                    .into_any_element(),
            );
        } else if gate.can_sync() {
            let refresh = if syncing {
                spinner("changes-syncing", ICON, theme.text)
            } else {
                Icon::new(HugeIcon::RefreshCw, px(ICON), theme.text)
                    .stroke(STROKE)
                    .into_any_element()
            };
            let count = |count: u64, arrow: &str| {
                (count > 0).then(|| {
                    div()
                        .flex_none()
                        .text_color(theme.text_tertiary)
                        .child(format!("{arrow}{count}"))
                })
            };
            buttons.push(
                secondary_button("changes-sync", "Sync changes", title, busy, theme)
                    .when(!busy, |button| {
                        button.on_click(cx.listener(|panel, _, window, cx| panel.sync(window, cx)))
                    })
                    .child(refresh)
                    .child(div().min_w_0().truncate().child("Sync changes"))
                    .children(count(index.sync.behind, "↓"))
                    .children(count(index.sync.ahead, "↑"))
                    .into_any_element(),
            );
        }
        if gate.shows_create_pr() {
            let disabled = !gate.can_create_pr() || busy;
            buttons.push(
                secondary_button(
                    "changes-create-pr",
                    "Create PR",
                    create_pr_title(index),
                    disabled,
                    theme,
                )
                .when(!disabled, |button| {
                    button.on_click(cx.listener(|panel, _, window, cx| panel.create_pr(window, cx)))
                })
                .child(if self.busy.as_deref() == Some("pr") {
                    spinner("changes-pr", ICON, theme.text)
                } else {
                    Icon::new(HugeIcon::GitPullRequest, px(ICON), theme.text)
                        .stroke(STROKE)
                        .into_any_element()
                })
                .child("Create PR")
                .into_any_element(),
            );
        }
        if gate.has_open_pr() {
            let disabled = !gate.can_view_pr() || busy;
            let url = self
                .pr
                .as_ref()
                .map(|pr| pr.url.clone())
                .unwrap_or_default();
            buttons.push(
                secondary_button(
                    "changes-view-pr",
                    view_pr_label(self.pr.as_ref()),
                    view_pr_title(self.pr.as_ref()),
                    disabled,
                    theme,
                )
                .when(!disabled, |button| {
                    button.on_click(move |_, _, cx| cx.open_url(&url))
                })
                .child(Icon::new(HugeIcon::ExternalLink, px(ICON), theme.text).stroke(STROKE))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(view_pr_label(self.pr.as_ref())),
                )
                .into_any_element(),
            );
        }
        Some(
            div()
                .mt(px(STACK_GAP))
                .flex()
                .flex_col()
                .gap(px(STACK_GAP))
                .children(buttons)
                .into_any_element(),
        )
    }

    fn section(&self, side: DiffSide, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (open, count) = match side {
            DiffSide::Staged => (
                self.staged_open,
                self.index.as_ref().map_or(0, |index| index.staged_total),
            ),
            DiffSide::Unstaged => (
                self.changes_open,
                self.index.as_ref().map_or(0, |index| index.unstaged_total),
            ),
        };
        let key = side.as_str();
        let (view_title, view_glyph) = match self.view {
            ChangesView::Tree => ("View as List", HugeIcon::ListBullet),
            ChangesView::List => ("View as Tree", HugeIcon::FolderTree),
        };
        let mut actions: Vec<(&'static str, &'static str, HugeIcon)> =
            vec![("open-all", "Open all changes", HugeIcon::FileDiff)];
        match side {
            DiffSide::Staged => {
                actions.push(("unstage-all", "Unstage all changes", HugeIcon::Minus))
            }
            DiffSide::Unstaged => {
                actions.push(("discard-all", "Discard all changes", HugeIcon::Undo2));
                actions.push(("stage-all", "Stage all changes", HugeIcon::Plus));
            }
        }
        let action_buttons = actions.into_iter().map(|(name, title, glyph)| {
            icon_action(format!("changes-{key}-{name}"), title, glyph, false, theme).on_click(
                cx.listener(move |panel, _, window, cx| match name {
                    "open-all" => cx.emit(ChangesEvent::OpenAllChanges(side)),
                    "unstage-all" => panel.run_all(FileAction::Unstage, window, cx),
                    "discard-all" => panel.run_all(FileAction::Discard, window, cx),
                    _ => panel.run_all(FileAction::Stage, window, cx),
                }),
            )
        });
        div()
            .flex()
            .h(px(ROW))
            .items_center()
            .gap(px(4.))
            .px(px(STACK_GAP))
            .child(
                div()
                    .id(gpui::ElementId::Name(
                        format!("changes-{key}-toggle").into(),
                    ))
                    .named(gpui::Role::Button, side_title(side))
                    .aria_expanded(open)
                    .reachable(minicode_outline(theme))
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(4.))
                    .on_click(cx.listener(move |panel, _, _, cx| panel.toggle_section(side, cx)))
                    .child(
                        Icon::new(
                            if open {
                                HugeIcon::ChevronDown
                            } else {
                                HugeIcon::ChevronRight
                            },
                            px(ICON),
                            theme.text_tertiary,
                        )
                        .stroke(STROKE),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_step(SECTION_TEXT)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_tertiary)
                            .child(SharedString::from(side_title(side).to_uppercase()))
                            .letter_spacing(px(SECTION_TEXT.size() * SECTION_TRACKING)),
                    )
                    .child(
                        div()
                            .ml(px(4.))
                            .flex()
                            .flex_none()
                            .h(px(BADGE))
                            .min_w(px(BADGE))
                            .px(px(4.))
                            .items_center()
                            .justify_center()
                            .rounded(RADIUS_DESKTOP.pill)
                            .bg(theme.fill_strong)
                            .text_step(BADGE_TEXT)
                            .text_color(theme.text_secondary)
                            .child(count.to_string()),
                    ),
            )
            .child(
                icon_action(
                    format!("changes-{key}-view"),
                    view_title,
                    view_glyph,
                    false,
                    theme,
                )
                .on_click(cx.listener(|panel, _, _, cx| panel.toggle_view(cx))),
            )
            .children(action_buttons)
            .into_any_element()
    }

    fn line(
        &self,
        at: usize,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(line) = self.lines.get(at) else {
            return div().into_any_element();
        };
        match line {
            Line::Empty(text) => div()
                .debug_selector(|| "changes-empty".into())
                .px(px(PAD_X))
                .py(px(BOX_PAD))
                .text_step(HEADER_TEXT)
                .text_color(theme.text_tertiary)
                .child(text.clone())
                .into_any_element(),
            Line::Notice(text) => div()
                .px(px(PAD_X))
                .py(px(4.))
                .text_step(HEADER_TEXT)
                .text_color(theme.text_tertiary)
                .child(text.clone())
                .into_any_element(),
            Line::Section(side) => self.section(*side, theme, cx),
            Line::Dir {
                side,
                path,
                name,
                depth,
                status,
                open,
            } => {
                let side = *side;
                let toggled = path.clone();
                let hover = theme.fill_subtle;
                div()
                    .id(gpui::ElementId::Name(
                        format!("changes-dir-{}-{path}", side.as_str()).into(),
                    ))
                    .named(gpui::Role::Button, name.clone())
                    .aria_expanded(*open)
                    .reachable(minicode_outline(theme))
                    .flex()
                    .w_full()
                    .h(px(ROW))
                    .items_center()
                    .gap(px(STACK_GAP))
                    .pl(px(BOX_PAD + *depth as f32 * DEPTH_STEP))
                    .pr(px(BOX_PAD))
                    .text_color(theme.text)
                    .group(ROW_FILL_GROUP)
                    .child(row_fill().group_hover(ROW_FILL_GROUP, move |style| style.bg(hover)))
                    .tooltip(tooltip(path.clone()))
                    .on_click(
                        cx.listener(move |panel, _, _, cx| panel.toggle_dir(side, &toggled, cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .size(px(TYPE_ICON))
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::new(
                                    if *open {
                                        HugeIcon::ChevronDown
                                    } else {
                                        HugeIcon::ChevronRight
                                    },
                                    px(ICON),
                                    theme.text_tertiary,
                                )
                                .stroke(STROKE),
                            ),
                    )
                    .child(if *open {
                        open_folder_type_icon(name, px(TYPE_ICON))
                    } else {
                        folder_type_icon(name, px(TYPE_ICON))
                    })
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_step(NAME_TEXT)
                            .font_weight(FontWeight::MEDIUM)
                            .child(name.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .w(px(STATUS_WIDTH))
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .size(px(DOT))
                                    .rounded_full()
                                    .bg(status.map_or(theme.text_faint, |status| {
                                        status_color(status, theme)
                                    })),
                            ),
                    )
                    .into_any_element()
            }
            Line::File { side, file, depth } => {
                self.file_line(at, *side, *file, *depth, theme, window, cx)
            }
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "a file line draws from its diff side, position, depth and theme"
    )]
    fn file_line(
        &self,
        at: usize,
        side: DiffSide,
        index: usize,
        depth: Option<usize>,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(file) = self.index.as_ref().and_then(|known| known.files.get(index)) else {
            return div().into_any_element();
        };
        let name = basename(&file.relative).to_owned();
        let folder = if depth.is_some() {
            ""
        } else {
            dirname(&file.relative)
        };
        let active = is_active(file, self.selected.as_ref(), side);
        let busy = self.busy.as_deref() == Some(file.relative.as_str());
        let hover = theme.fill_subtle;
        let key = format!("{}-{}", side.as_str(), file.relative);
        let row_focus = window
            .use_keyed_state(
                gpui::ElementId::Name(format!("changes-row-{key}").into()),
                cx,
                |_, cx| cx.focus_handle(),
            )
            .read(cx)
            .clone();
        let show_actions =
            active || self.hovered == Some(at) || row_focus.contains_focused(window, cx);
        let mut actions: Vec<(&'static str, &'static str, HugeIcon, FileAction)> = Vec::new();
        if side == DiffSide::Unstaged {
            actions.push((
                "discard",
                "Discard changes",
                HugeIcon::Undo2,
                FileAction::Discard,
            ));
        }
        actions.push(match side {
            DiffSide::Staged => (
                "unstage",
                "Unstage changes",
                HugeIcon::Minus,
                FileAction::Unstage,
            ),
            DiffSide::Unstaged => ("stage", "Stage changes", HugeIcon::Plus, FileAction::Stage),
        });
        let actions =
            show_actions.then(|| {
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .children(actions.into_iter().map(|(name, title, glyph, action)| {
                        icon_action(format!("changes-{name}-{key}"), title, glyph, busy, theme)
                            .when(!busy, |button| {
                                button.on_click(cx.listener(move |panel, _, window, cx| {
                                    panel.run_file(index, action, window, cx)
                                }))
                            })
                    }))
            });
        div()
            .id(gpui::ElementId::Name(format!("changes-file-{key}").into()))
            .track_focus(&row_focus)
            .flex()
            .w_full()
            .h(px(ROW))
            .items_center()
            .gap(px(4.))
            .pr(px(BOX_PAD))
            .pl(px(match depth {
                Some(depth) => BOX_PAD + depth as f32 * DEPTH_STEP,
                None => BOX_PAD,
            }))
            .text_color(theme.text)
            .group(ROW_FILL_GROUP)
            .child(
                row_fill()
                    .when(active, |fill| fill.bg(theme.fill_selected))
                    .when(!active, |fill| {
                        fill.group_hover(ROW_FILL_GROUP, move |style| style.bg(hover))
                    }),
            )
            .on_hover(
                cx.listener(move |panel, hovering: &bool, _, cx| {
                    panel.hover_line(at, *hovering, cx)
                }),
            )
            .child(
                div()
                    .id(gpui::ElementId::Name(format!("changes-open-{key}").into()))
                    .named(gpui::Role::Button, file.relative.clone())
                    .reachable(minicode_outline(theme))
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .gap(px(STACK_GAP))
                    .tooltip(tooltip(file.relative.clone()))
                    .on_click(cx.listener(move |panel, event: &ClickEvent, _, cx| {
                        panel.open_file(index, side, event.click_count() > 1, cx)
                    }))
                    .when(depth.is_some(), |button| {
                        button.child(div().flex_none().size(px(TYPE_ICON)))
                    })
                    .child(file_type_icon(&name, px(TYPE_ICON)))
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .flex_1()
                            .items_baseline()
                            .overflow_hidden()
                            .child(
                                div()
                                    .flex_none()
                                    .text_step(NAME_TEXT)
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(name),
                            )
                            .when(!folder.is_empty(), |text| {
                                text.child(
                                    div()
                                        .ml(px(STACK_GAP))
                                        .min_w_0()
                                        .truncate()
                                        .text_step(SMALL_TEXT)
                                        .text_color(theme.text_faint)
                                        .child(folder.to_owned()),
                                )
                            }),
                    ),
            )
            .children(actions)
            .child(
                div()
                    .flex_none()
                    .w(px(STATUS_WIDTH))
                    .flex()
                    .justify_end()
                    .font_family(mono_family(cx))
                    .text_step(SMALL_TEXT)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(status_color(file.status, theme))
                    .child(status_letter(file.status)),
            )
            .into_any_element()
    }

    fn menu(&self, cx: &mut Context<Self>) -> Option<ActionMenu> {
        let kind = self.menu?;
        let panel = cx.entity().downgrade();
        let close = {
            let panel = panel.clone();
            move |_: Dismiss, _: &mut Window, cx: &mut App| {
                let _ = panel.update(cx, |panel, cx| {
                    panel.menu = None;
                    cx.notify();
                });
            }
        };
        let gate = self.gate(cx);
        let item =
            |label: &'static str,
             run: fn(&mut ChangesPanel, &mut Window, &mut Context<ChangesPanel>)| {
                let panel = panel.clone();
                MenuItem::new(label, move |window, cx| {
                    let _ = panel.update(cx, |panel, cx| {
                        panel.menu = None;
                        run(panel, window, cx);
                        cx.notify();
                    });
                })
            };
        Some(match kind {
            MenuKind::Branch => {
                let pulling = self.busy.as_deref() == Some("pull");
                ActionMenu::new(
                    "changes-branch-menu",
                    Anchor::Slot(self.branch_anchor.clone()),
                    "Branch actions",
                    close,
                )
                .width(px(BRANCH_MENU_WIDTH))
                .entry(
                    item(
                        if pulling { "Pulling…" } else { "Pull" },
                        |panel, window, cx| panel.pull(window, cx),
                    )
                    .icon(if pulling {
                        HugeIcon::Loader
                    } else {
                        HugeIcon::RefreshCw
                    })
                    .disabled(self.busy.is_some() || !gate.can_pull()),
                )
            }
            MenuKind::Commit => ActionMenu::new(
                "changes-commit-menu",
                Anchor::Slot(self.commit_anchor.clone()),
                "Commit options",
                close,
            )
            .width(px(COMMIT_MENU_WIDTH))
            .entry(
                item("Commit & Push", |panel, window, cx| {
                    panel.commit(true, false, window, cx)
                })
                .icon(HugeIcon::ArrowUp)
                .disabled(!gate.can_commit_push()),
            )
            .entry(
                item("Commit, Push & Create PR", |panel, window, cx| {
                    panel.commit(true, true, window, cx)
                })
                .icon(HugeIcon::GitPullRequest)
                .disabled(!gate.can_commit_push_pr()),
            )
            .entry(MenuEntry::Separator)
            .entry(
                item("Amend Last Commit", |panel, window, cx| {
                    panel.toggle_amend(window, cx)
                })
                .icon(HugeIcon::PenLine)
                .selected(self.amend.is_some()),
            ),
        })
    }
}

impl Render for ChangesPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        if !self.has_project() {
            return div()
                .w_full()
                .px(px(PAD_X))
                .py(px(BOX_PAD))
                .text_step(HEADER_TEXT)
                .text_color(theme.text_tertiary)
                .child(NO_PROJECT)
                .into_any_element();
        }
        let menu = self.menu(cx);
        div()
            .debug_selector(|| "changes-content".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .size_full()
            .overflow_hidden()
            .child(self.header(&theme, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .child(self.commit_box(&theme, cx))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .py(px(4.))
                            .child(
                                list(
                                    self.list.state().clone(),
                                    cx.processor(move |panel, at, window, cx| {
                                        panel.line(at, &theme, window, cx)
                                    }),
                                )
                                .flex_1()
                                .h_full(),
                            )
                            .child(self.list.scrollbar()),
                    ),
            )
            .children(menu)
            .line_height(relative(1.))
            .into_any_element()
    }
}
