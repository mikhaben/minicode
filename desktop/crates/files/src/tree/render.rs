use super::*;
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::row_fill::{ROW_FILL_GROUP, row_fill};
use minicode_ui::type_scale::TypeScaled;
use minicode_ui::{InputLook, TextInput};

impl FileTree {
    fn render_menu(&self, cx: &mut Context<Self>) -> Option<ActionMenu> {
        let (target, at) = self.menu.clone()?;
        let paste_parent = if target.is_dir {
            target.path.clone()
        } else {
            parent_path(&target.path).to_owned()
        };
        let paste_blocked = self
            .clip
            .as_ref()
            .is_some_and(|clip| clip.is_dir && is_equal_or_inside(&paste_parent, &clip.path));
        let root = target.root;
        let tree = cx.entity().downgrade();
        let item = |id: &'static str, label: &'static str, glyph: minicode_ui::Glyph| {
            let tree = tree.clone();
            let target = target.clone();
            MenuItem::new(label, move |window, cx| {
                let _ = tree.update(cx, |tree, cx| {
                    tree.menu = None;
                    tree.run_action(id, target.clone(), window, cx);
                    cx.notify();
                });
            })
            .icon(glyph)
        };
        let mut entries: Vec<MenuEntry> = vec![
            item("new-file", "New File", HugeIcon::FilePlus.into()).into(),
            item("new-folder", "New Folder", HugeIcon::FolderPlus.into()).into(),
            MenuEntry::Separator,
            item("cut", "Cut", HugeIcon::FileMinusCorner.into())
                .shortcut(format!("{MOD}X"))
                .disabled(root)
                .into(),
            item("copy", "Copy", HugeIcon::Copy.into())
                .shortcut(format!("{MOD}C"))
                .disabled(root)
                .into(),
            item(
                "paste",
                "Paste",
                minicode_ui::LucideIcon::ClipboardPaste.into(),
            )
            .shortcut(format!("{MOD}V"))
            .disabled(paste_blocked || (self.clip.is_none() && !self.local))
            .into(),
            item("duplicate", "Duplicate", HugeIcon::FilePlusCorner.into())
                .disabled(root)
                .into(),
            MenuEntry::Separator,
            item("copy-path", "Copy Path", HugeIcon::Link.into())
                .shortcut(format!("{MOD}{SHIFT}C"))
                .into(),
            item(
                "copy-relative-path",
                "Copy Relative Path",
                HugeIcon::CornerDownRight.into(),
            )
            .into(),
            MenuEntry::Separator,
            item("rename", "Rename", HugeIcon::Pencil.into())
                .shortcut("F2")
                .disabled(root)
                .into(),
            item("delete", "Delete", HugeIcon::Trash2.into())
                .shortcut("⌫")
                .disabled(root)
                .danger(true)
                .into(),
            MenuEntry::Separator,
            item(
                "open-terminal",
                "Open in Terminal",
                HugeIcon::Terminal.into(),
            )
            .disabled(!matches!(
                self.machine.status(cx),
                Some(minicode_connection::link::MachineStatus::Open { .. })
            ))
            .into(),
        ];
        if self.local {
            if !target.is_dir && is_html_file(&target.path) {
                entries.push(
                    item(
                        "open-browser",
                        OPEN_IN_BROWSER_LABEL,
                        HugeIcon::Globe.into(),
                    )
                    .into(),
                );
            }
            entries.push(item("reveal", REVEAL_LABEL, REVEAL_ICON.into()).into());
        }
        let close = {
            let tree = tree.clone();
            move |_: Dismiss, _: &mut Window, cx: &mut App| {
                let _ = tree.update(cx, |tree, cx| {
                    tree.menu = None;
                    cx.notify();
                });
            }
        };
        Some(
            ActionMenu::new("file-tree-menu", Anchor::Point(at), "File actions", close)
                .width(px(MENU_WIDTH))
                .entries(entries),
        )
    }

    fn current(&self) -> (String, bool) {
        let path = self.selected.clone().unwrap_or_else(|| self.cwd.clone());
        let is_dir = self.is_dir_at(&path);
        (path, is_dir)
    }

    fn header_button(
        id: &'static str,
        label: &'static str,
        glyph: HugeIcon,
        theme: &Theme,
    ) -> gpui::Stateful<gpui::Div> {
        let ink = theme.text_tertiary;
        let hover_ink = theme.text;
        let hover_fill = theme.fill_subtle;
        div()
            .id(id)
            .debug_selector(move || id.into())
            .named(gpui::Role::Button, label)
            .reachable(minicode_outline(theme))
            .group(id)
            .h(px(HEADER_BUTTON_HEIGHT))
            .min_w_0()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .rounded(RADIUS_DESKTOP.sm)
            .hover(move |style| style.bg(hover_fill))
            .tooltip(minicode_ui::tooltip::tooltip(label))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .child(
                Icon::new(glyph, px(HEADER_ICON), ink)
                    .stroke(ICON_STROKE)
                    .group_hover_color(id, hover_ink),
            )
    }

    fn line(&self, index: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let note_pad = |depth: usize| px(NOTE_PAD_LEFT + depth as f32 * DEPTH_STEP);
        let row_pad = |depth: usize| px(ROW_PAD_LEFT + depth as f32 * DEPTH_STEP);
        let chevron = |open: bool| {
            Icon::new(
                if open {
                    HugeIcon::ChevronDown
                } else {
                    HugeIcon::ChevronRight
                },
                px(CHEVRON),
                theme.text_tertiary,
            )
            .stroke(ICON_STROKE)
        };
        let chevron_box = || {
            div()
                .size(px(CHEVRON_BOX))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
        };
        match self.lines[index].clone() {
            Line::Note { depth, text } => div()
                .pl(note_pad(depth))
                .pr(px(PAD_RIGHT))
                .truncate()
                .text_step(NOTE_TEXT)
                .text_color(theme.text_tertiary)
                .child(text)
                .into_any_element(),
            Line::Issue { depth, text, error } => {
                div()
                    .debug_selector(|| "file-tree-issue".into())
                    .pl(note_pad(depth))
                    .pr(px(PAD_RIGHT))
                    .pb(px(4.))
                    .text_step(NOTE_TEXT)
                    .line_height(px(NOTE_LINE))
                    .text_color(if error { theme.failed } else { theme.needs })
                    .child(div().flex().flex_wrap().children(text.into_iter().map(
                        |(part, bold)| {
                            div()
                                .when(bold, |part| part.font_weight(FontWeight::SEMIBOLD))
                                .child(part)
                        },
                    )))
                    .into_any_element()
            }
            Line::Name { depth, is_dir } => {
                let leaf = leaf_name(self.name.read(cx).text()).to_owned();
                div()
                    .key_context("FileTreeName")
                    .on_action(cx.listener(|tree, _: &CancelName, window, cx| {
                        tree.finish_name(false, window, cx)
                    }))
                    .h(px(ROW))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(ROW_GAP))
                    .bg(theme.fill_control)
                    .pl(row_pad(depth))
                    .pr(px(PAD_RIGHT))
                    .child(chevron_box().when(is_dir, |slot| slot.child(chevron(false))))
                    .child(if is_dir {
                        folder_type_icon(&leaf, px(TYPE_ICON))
                    } else {
                        file_type_icon(&leaf, px(TYPE_ICON))
                    })
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .when(self.name_busy, |field| field.opacity(CUT_OPACITY))
                            .child(TextInput::new(
                                "file-tree-name",
                                self.name.clone(),
                                InputLook {
                                    border: Some(theme.accent),
                                    focus_border: Some(theme.accent),
                                    ..InputLook::minicode(theme)
                                        .height(px(NAME_BOX_HEIGHT))
                                        .padding_x(px(NAME_BOX_PAD_X))
                                        .radius(RADIUS_DESKTOP.xs)
                                        .fill(theme.fill_control)
                                        .text(ENTRY_TEXT)
                                },
                            )),
                    )
                    .into_any_element()
            }
            Line::Entry { entry, depth, open } => {
                let selected = self.selected.as_deref() == Some(entry.path.as_str());
                let cut = self
                    .clip
                    .as_ref()
                    .is_some_and(|clip| clip.cut && clip.path == entry.path);
                let over = self.drag_over.as_deref() == Some(entry.path.as_str());
                let lifted =
                    cx.has_active_drag() && self.lifted.as_deref() == Some(entry.path.as_str());
                let status = if entry.is_dir {
                    self.statuses.dirs.get(&entry.path)
                } else {
                    self.statuses.files.get(&entry.path)
                };
                let git = status.and_then(|status| git_ink(*status, theme));
                let path = entry.path.clone();
                let open_path = entry.path.clone();
                let menu_path = entry.path.clone();
                let drop_path = entry.path.clone();
                let over_path = entry.path.clone();
                let is_dir = entry.is_dir;
                let selector = format!("file-row-{}", entry.path);
                let probe = minicode_ui::locator::locator(
                    cx,
                    minicode_ui::locator::Target::Press,
                    Some(selector.clone().into()),
                    entry.name.clone().into(),
                );
                let hover_fill = theme.fill_subtle;
                let dragged = DraggedFile {
                    path: entry.path.clone(),
                    name: entry.name.clone(),
                    machine: self.machine.clone(),
                };
                let dragging = cx.entity().downgrade();
                div()
                    .id(("file-row", index))
                    .relative()
                    .children(probe)
                    .debug_selector(move || selector.clone())
                    .named(gpui::Role::TreeItem, entry.name.clone())
                    .when(is_dir, |row| row.aria_expanded(open))
                    .aria_selected(selected)
                    .reachable(minicode_outline(theme))
                    .h(px(ROW))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(ROW_GAP))
                    .pl(row_pad(depth))
                    .pr(px(PAD_RIGHT))
                    .text_step(ENTRY_TEXT)
                    .line_height(relative(1.))
                    .text_color(theme.text)
                    .group(ROW_FILL_GROUP)
                    .child(
                        row_fill()
                            .when(selected, |fill| fill.bg(theme.fill_selected))
                            .when(!selected, move |fill| {
                                fill.group_hover(ROW_FILL_GROUP, move |style| style.bg(hover_fill))
                            })
                            .when(over, |fill| fill.bg(theme.accent.opacity(DROP_TINT))),
                    )
                    .when(cut, |row| row.opacity(CUT_OPACITY))
                    .when(lifted, |row| {
                        row.opacity(LIFTED_OPACITY)
                            .child(minicode_ui::reorder::grabbing_cursor())
                    })
                    .when(!is_dir, move |row| {
                        row.on_drag(dragged, move |file, cursor, _, cx| {
                            let path = file.path.clone();
                            let _ = dragging.update(cx, |tree, cx| {
                                tree.lifted = Some(path.clone());
                                tree.select(path, cx)
                            });
                            cx.new(|_| FileDragPreview::new(file, cursor))
                        })
                    })
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_click(
                        cx.listener(move |tree, event: &gpui::ClickEvent, window, cx| {
                            if !event.is_keyboard() {
                                window.focus(&tree.focus, cx);
                            }
                            tree.select(path.clone(), cx);
                            if is_dir {
                                tree.toggle(&path, cx);
                            } else {
                                cx.emit(TreeEvent::Open {
                                    path: open_path.clone(),
                                    pin: event.click_count() >= 2,
                                });
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |tree, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            tree.open_menu(
                                Target {
                                    path: menu_path.clone(),
                                    is_dir,
                                    root: false,
                                },
                                event.position,
                                cx,
                            );
                        }),
                    )
                    .on_drag_move::<ExternalPaths>(cx.listener(
                        move |tree, event: &gpui::DragMoveEvent<ExternalPaths>, _, cx| {
                            if event.bounds.contains(&event.event.position) {
                                let target = tree.create_parent(Some(&over_path));
                                if tree.drag_over.as_ref() != Some(&target) {
                                    tree.drag_over = Some(target);
                                    cx.notify();
                                }
                            }
                        },
                    ))
                    .on_drop(cx.listener(move |tree, paths: &ExternalPaths, window, cx| {
                        tree.drag_over = None;
                        let dest = tree.create_parent(Some(&drop_path));
                        let paths = paths
                            .paths()
                            .iter()
                            .map(|path| path.to_string_lossy().into_owned())
                            .collect();
                        tree.copy_into(paths, dest, window, cx);
                    }))
                    .child(chevron_box().when(is_dir, |slot| slot.child(chevron(open))))
                    .child(if is_dir && open {
                        open_folder_type_icon(&entry.name, px(TYPE_ICON))
                    } else if is_dir {
                        folder_type_icon(&entry.name, px(TYPE_ICON))
                    } else {
                        file_type_icon(&entry.name, px(TYPE_ICON))
                    })
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .line_height(relative(LABEL_LEADING))
                            .when(entry.ignored, |label| {
                                label.italic().text_color(theme.text_tertiary)
                            })
                            .when_some(git.filter(|_| !entry.ignored), |label, ink| {
                                label.text_color(ink)
                            })
                            .child(entry.name.clone()),
                    )
                    .into_any_element()
            }
        }
    }
}

impl Render for FileTree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        if !self.available() {
            return div()
                .px(px(ERROR_PAD_X))
                .py(px(8.))
                .text_step(NOTE_TEXT)
                .text_color(theme.text_tertiary)
                .child("No project folder")
                .into_any_element();
        }
        if let Some((search, _)) = &self.search {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .child(search.clone())
                .into_any_element();
        }
        let root_open = self.expanded.contains(&self.cwd);
        let name: SharedString = self
            .label
            .clone()
            .filter(|label| !label.trim().is_empty())
            .unwrap_or_else(|| basename(&self.cwd).to_owned())
            .to_uppercase()
            .into();
        let tree_label = format!("{name} files");
        let root_over = self.drag_over.as_deref() == Some(self.cwd.as_str());
        let entity = cx.entity();
        let list_theme = theme;
        let menu = self.render_menu(cx);
        div()
            .id("file-tree")
            .relative()
            .children(minicode_ui::locator::surface(cx, "files-tree", "Files"))
            .key_context("FileTree")
            .track_focus(&self.focus)
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .on_action(cx.listener(|tree, _: &RenameSelected, window, cx| {
                let (path, _) = tree.current();
                tree.start_rename(path, window, cx)
            }))
            .on_action(cx.listener(|tree, _: &DeleteSelected, window, cx| {
                let (path, _) = tree.current();
                tree.delete(path, window, cx)
            }))
            .on_action(cx.listener(|tree, _: &ClearCut, _, cx| {
                if tree.clip.as_ref().is_some_and(|clip| clip.cut) {
                    tree.clip = None;
                    tree.rebuild(cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|tree, _: &CopyEntry, _, cx| {
                let (path, is_dir) = tree.current();
                tree.set_clip(false, path, is_dir, cx);
            }))
            .on_action(cx.listener(|tree, _: &CutEntry, _, cx| {
                let (path, is_dir) = tree.current();
                tree.set_clip(true, path, is_dir, cx);
            }))
            .on_action(cx.listener(|tree, _: &PasteEntry, window, cx| {
                let (path, _) = tree.current();
                tree.paste(path, window, cx)
            }))
            .on_action(cx.listener(|tree, _: &CopyPath, _, cx| {
                let (path, _) = tree.current();
                cx.write_to_clipboard(ClipboardItem::new_string(path));
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|tree, event: &MouseDownEvent, _, cx| {
                    let target = Target {
                        path: tree.cwd.clone(),
                        is_dir: true,
                        root: true,
                    };
                    tree.open_menu(target, event.position, cx);
                }),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(1.))
                    .h(px(HEADER_HEIGHT))
                    .px(px(HEADER_PAD_X))
                    .border_b_1()
                    .border_color(theme.stroke_separator)
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .child(
                        Self::header_button(
                            "file-tree-new-file",
                            "New File",
                            HugeIcon::FilePlus,
                            &theme,
                        )
                        .on_click(cx.listener(|tree, _, window, cx| {
                            tree.start_create(false, None, window, cx)
                        })),
                    )
                    .child(
                        Self::header_button(
                            "file-tree-new-folder",
                            "New Folder",
                            HugeIcon::FolderPlus,
                            &theme,
                        )
                        .on_click(cx.listener(|tree, _, window, cx| {
                            tree.start_create(true, None, window, cx)
                        })),
                    )
                    .child(
                        Self::header_button(
                            "file-tree-collapse",
                            "Collapse All",
                            HugeIcon::FoldVertical,
                            &theme,
                        )
                        .on_click(cx.listener(|tree, _, _, cx| tree.collapse_all(cx))),
                    )
                    .child(
                        Self::header_button(
                            "file-tree-search",
                            "Search in files",
                            HugeIcon::Search,
                            &theme,
                        )
                        .children(minicode_ui::locator::locator(
                            cx,
                            minicode_ui::locator::Target::Press,
                            Some("file-tree-search".into()),
                            "Search in files".into(),
                        ))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(TreeEvent::Search))),
                    ),
            )
            .child(
                div()
                    .h(px(ROOT_HEIGHT))
                    .flex_none()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .id("file-tree-root")
                            .debug_selector(|| "file-tree-root".into())
                            .named(gpui::Role::Button, name.clone())
                            .aria_expanded(root_open)
                            .reachable(minicode_outline(&theme))
                            .h_full()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap(px(ROW_GAP))
                            .pl(px(ROW_PAD_LEFT))
                            .when(root_over, |row| {
                                row.child(row_fill().bg(theme.accent.opacity(DROP_TINT)))
                            })
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.prevent_default()
                            })
                            .on_click(cx.listener(|tree, event: &gpui::ClickEvent, window, cx| {
                                if !event.is_keyboard() {
                                    window.focus(&tree.focus, cx);
                                }
                                let cwd = tree.cwd.clone();
                                tree.select(cwd.clone(), cx);
                                tree.toggle(&cwd, cx);
                            }))
                            .child(
                                div()
                                    .size(px(CHEVRON_BOX))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        Icon::new(
                                            if root_open {
                                                HugeIcon::ChevronDown
                                            } else {
                                                HugeIcon::ChevronRight
                                            },
                                            px(CHEVRON),
                                            theme.text_tertiary,
                                        )
                                        .stroke(ICON_STROKE),
                                    ),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_step(ROOT_TEXT)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .letter_spacing(px(ROOT_TEXT.size() * ROOT_TRACKING))
                                    .text_color(theme.text_tertiary)
                                    .child(name),
                            ),
                    ),
            )
            .children(self.op_error.clone().map(|error| {
                div()
                    .debug_selector(|| "file-tree-error".into())
                    .px(px(ERROR_PAD_X))
                    .py(px(ERROR_PAD_Y))
                    .text_step(NOTE_TEXT)
                    .line_height(px(NOTE_LINE))
                    .text_color(theme.failed)
                    .child(error)
            }))
            .child(
                div()
                    .id("file-tree-rows")
                    .named(gpui::Role::Tree, tree_label)
                    .flex_1()
                    .min_h_0()
                    .on_drop(cx.listener(|tree, paths: &ExternalPaths, window, cx| {
                        tree.drag_over = None;
                        let dest = tree.cwd.clone();
                        let paths = paths
                            .paths()
                            .iter()
                            .map(|path| path.to_string_lossy().into_owned())
                            .collect();
                        tree.copy_into(paths, dest, window, cx);
                    }))
                    .flex()
                    .when(root_open, |rows| {
                        rows.child(
                            list(self.rows.state().clone(), move |index, _, cx| {
                                let theme = list_theme;
                                entity.update(cx, |tree, cx| tree.line(index, &theme, cx))
                            })
                            .flex_1()
                            .h_full(),
                        )
                        .child(self.rows.scrollbar())
                    }),
            )
            .children(menu)
            .into_any_element()
    }
}
