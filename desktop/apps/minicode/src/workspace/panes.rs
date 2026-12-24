use super::*;
use crate::window::TitlebarDrag;

impl Workspace {
    pub(super) fn sync_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.decks.take_refused() {
            self.report(
                minicode_app_client::rules::worktree_reservations::REMOVING_MESSAGE.to_owned(),
            );
        }
        let open = files_in_workspace_tabs(self.decks.tabs())
            .into_iter()
            .map(|file| file.id.clone())
            .collect::<HashSet<_>>();
        self.previews.retain(|id, _| open.contains(id));
        self.editors.retain(|id, _| open.contains(id));
        self.sync_editor_activity(window, cx);
        self.sync_subagent_tabs(window, cx);
        self.sync_session_changes_tabs(window, cx);
        self.sync_artifact_tabs(window, cx);
        self.reviews.retain(|id, _| open.contains(id));
        if self.sync_review(window, cx) {
            return;
        }
        let Some(file) = self
            .decks
            .active_file()
            .filter(|file| is_filesystem_tab(file) && !is_changes_tab(file))
            .cloned()
        else {
            return;
        };
        if self.previews.contains_key(&file.id) || self.editors.contains_key(&file.id) {
            return;
        }
        let (env, path) = host_path(&file.path);
        let Some(machine) = self.machine_of(env.as_deref()) else {
            return;
        };
        let cwd = host_path(&file.cwd).1;
        if is_image_path(&file.path) {
            let local = env.is_none();
            let preview = cx.new(|cx| ImageFile::new(path, cwd, machine, local, window, cx));
            self.previews.insert(file.id, preview);
            return;
        }
        let review = file.review.then_some(file.change_kind).flatten();
        let pane = cx.new(|cx| EditorPane::new(machine, path, cwd, review, window, cx));
        let events = cx.subscribe_in(&pane, window, |workspace, pane, event, window, cx| {
            workspace.editor_event(pane, event, window, cx)
        });
        pane.update(cx, |pane, cx| pane.set_active(true, window, cx));
        self.editors.insert(file.id, (pane, events));
    }

    fn sync_editor_activity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.decks.active_file().map(|file| file.id.clone());
        let unobstructed = self.editor_preview_unobstructed(cx);
        for (id, (pane, _)) in &self.editors {
            let shown = active.as_deref() == Some(id.as_str());
            pane.update(cx, |pane, cx| {
                pane.set_preview_unobstructed(unobstructed, cx);
                pane.set_active(shown, window, cx);
            });
        }
    }

    pub(super) fn editor_preview_unobstructed(&self, cx: &gpui::App) -> bool {
        self.settings_view.is_none()
            && self.overlays.read(cx).top().is_none()
            && self.menu.is_none()
            && self.tab_menu.is_none()
            && self.narrow.menu.is_none()
            && self
                .menu_bar
                .active
                .filter(|_| self.menu_bar.shown())
                .is_none()
            && self.projects_ui.menu.is_none()
            && self.picks.menu.is_none()
            && !self.inbox_menu_open()
            && !self.inbox_mute_custom_open()
            && self.link_dialog().is_none()
            && self.automations_state.confirm.is_none()
            && self.inbox().is_none()
            && self.automations_view().is_none()
            && !self.notes.open
            && !self.any_notice_card_visible(cx)
            && !self.dragging.is_lifting()
            && !cx.has_active_drag()
            && !crate::settings::runtime::prompts(cx)
                .is_some_and(|prompts| prompts.read(cx).has_prompt())
    }

    pub(super) fn set_editor_preview_unobstructed(
        &self,
        unobstructed: bool,
        cx: &mut Context<Self>,
    ) {
        for (pane, _) in self.editors.values() {
            pane.update(cx, |pane, cx| {
                pane.set_preview_unobstructed(unobstructed, cx)
            });
        }
    }

    pub(super) fn sync_editor_preview_obstruction(&self, cx: &mut Context<Self>) {
        self.set_editor_preview_unobstructed(self.editor_preview_unobstructed(cx), cx);
    }

    pub(super) fn sync_review(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(file) = self
            .decks
            .active_file()
            .filter(|file| is_changes_tab(file) || is_commit_tab(file))
            .cloned()
        else {
            return false;
        };
        let (env, cwd) = host_path(&file.cwd);
        let focus = (
            (file.path != file.cwd).then(|| host_path(&file.path).1),
            file.change_kind.map(|kind| match kind {
                ChangeKind::Staged => DiffSide::Staged,
                ChangeKind::Unstaged => DiffSide::Unstaged,
            }),
        );
        match self.reviews.get_mut(&file.id) {
            Some(Review::Working {
                diff, focus: shown, ..
            }) => {
                if *shown != focus {
                    *shown = focus.clone();
                    let (path, kind) = focus;
                    diff.update(cx, |diff, cx| diff.set_focus(path, kind, cx));
                }
                return true;
            }
            Some(Review::Commit { .. }) => return true,
            None => {}
        }
        let Some(machine) = self.machine_of(env.as_deref()) else {
            return true;
        };
        let review = match &file.commit {
            Some(commit) => {
                let sha = commit.sha.clone();
                let diff = cx.new(|cx| CommitDiff::new(machine, cwd, sha, cx));
                let events = cx.subscribe_in(&diff, window, |workspace, _, event, window, cx| {
                    let CommitDiffEvent::Comment(text) = event;
                    workspace.add_to_chat(text, window, cx)
                });
                Review::Commit {
                    diff,
                    _events: events,
                }
            }
            None => {
                let (path, kind) = focus.clone();
                let diff = cx.new(|cx| WorkingTreeDiff::new(machine, cwd, path, kind, cx));
                let events =
                    cx.subscribe_in(
                        &diff,
                        window,
                        |workspace, _, event, window, cx| match event {
                            WorkingDiffEvent::Comment(text) => {
                                workspace.add_to_chat(text, window, cx)
                            }
                            WorkingDiffEvent::Mutated(rewritten) => {
                                workspace.git_mutated(rewritten, cx)
                            }
                        },
                    );
                Review::Working {
                    diff,
                    focus,
                    _events: events,
                }
            }
        };
        self.reviews.insert(file.id, review);
        true
    }

    pub(super) fn editor_event(
        &mut self,
        pane: &Entity<EditorPane>,
        event: &EditorPaneEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            EditorPaneEvent::Dirty(dirty) => {
                if *dirty {
                    self.pin_edited(pane, cx);
                }
                cx.notify()
            }
            EditorPaneEvent::Written => {
                if let Some(changes) = &self.changes {
                    changes.view.update(cx, |panel, cx| panel.reload(cx));
                }
                if let Some(tree) = &self.tree {
                    tree.view.update(cx, |tree, cx| tree.resume(cx));
                }
            }
            EditorPaneEvent::ToChat(text) => self.add_to_chat(text, window, cx),
            EditorPaneEvent::OpenFile(path) => {
                if let Some(cwd) = self.decks.active_file().map(|file| file.cwd.clone()) {
                    self.open_code_path(path, cwd, window, cx);
                }
            }
            EditorPaneEvent::Problem(problem) => {
                self.report(problem.clone());
                cx.notify();
            }
        }
    }

    fn pin_edited(&mut self, pane: &Entity<EditorPane>, cx: &mut Context<Self>) {
        let Some(file_id) = self
            .editors
            .iter()
            .find(|(_, (open, _))| open == pane)
            .map(|(id, _)| id.clone())
        else {
            return;
        };
        if self.decks.pin(&file_id) {
            self.save_decks(cx);
        }
    }

    pub(super) fn file_dirty(&self, file_id: &str, cx: &gpui::App) -> bool {
        self.editors
            .get(file_id)
            .is_some_and(|(pane, _)| pane.read(cx).is_dirty(cx))
    }

    pub(super) fn render_content(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(inbox) = self.inbox() {
            return inbox.clone().into_any_element();
        }
        if let Some(view) = self.automations_view() {
            return AnyView::from(view).cached(pane()).into_any_element();
        }
        if self.notes.open
            && let Some(view) = &self.notes.view
        {
            return AnyView::from(view.clone())
                .cached(pane())
                .into_any_element();
        }
        let preview = self
            .decks
            .active_file()
            .and_then(|file| self.previews.get(&file.id))
            .map(|preview| AnyView::from(preview.clone()).cached(pane()));
        let editor = self
            .decks
            .active_file()
            .and_then(|file| self.editors.get(&file.id))
            .map(|(editor, _)| AnyView::from(editor.clone()).cached(pane()));
        let review = self
            .decks
            .active_file()
            .and_then(|file| self.reviews.get(&file.id))
            .map(|review| review.view().cached(pane()));
        let main = div()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .children(
                self.decks
                    .active_session()
                    .and(self.open.clone())
                    .map(|view| {
                        minicode_ui::orb::layer(
                            "session-pane-orbs",
                            view.cached(gpui::StyleRefinement::default().size_full().min_w_0()),
                        )
                    }),
            )
            .children(
                self.decks
                    .tabs()
                    .is_empty()
                    .then(|| super::empty_quote::empty_quote(theme(cx))),
            )
            .children(self.remote_tab_notice(&theme(cx).clone(), cx))
            .children(
                self.new_session_draft()
                    .map(|draft| AnyView::from(draft.clone()).cached(pane())),
            )
            .children(preview)
            .children(editor)
            .children(review)
            .children(
                self.subagent_tab_view()
                    .map(|view| AnyView::from(view).cached(pane())),
            )
            .children(
                self.session_changes_view()
                    .map(|view| AnyView::from(view).cached(pane())),
            )
            .children(
                self.artifact_view()
                    .map(|view| AnyView::from(view).cached(pane())),
            )
            .relative()
            .child(self.pane_room.probe())
            .children(self.overview_panel(window, cx))
            .children(self.history_panel(window, cx))
            .children(self.active_linked_panel())
            .children(self.linked_notice(cx));
        let Some((side, size)) = self.terminals.read(cx).shown() else {
            return main.into_any_element();
        };
        let dock = div()
            .flex_none()
            .min_h_0()
            .min_w_0()
            .map(|dock| {
                if side.is_vertical() {
                    dock.h(px(size as f32)).w_full()
                } else {
                    dock.w(px(size as f32)).h_full()
                }
            })
            .child(
                self.terminals.clone().cached(
                    gpui::StyleRefinement::default()
                        .size_full()
                        .min_h_0()
                        .min_w_0(),
                ),
            );
        let area = div().flex().flex_1().min_h_0().min_w_0();
        match side {
            DockSide::Bottom => area.flex_col().child(main).child(dock),
            DockSide::Top => area.flex_col().child(dock).child(main),
            DockSide::Left => area.child(dock).child(main),
            DockSide::Right => area.child(main).child(dock),
        }
        .into_any_element()
    }

    pub(super) fn render_strip(&self, cx: &gpui::App) -> Option<AnyElement> {
        title_tabs::strip_visible(self.title_tab_strip_visible(cx), cfg!(target_os = "macos"))
            .then(|| self.parts.tab_strip())
    }

    pub(super) fn strip(&self, cx: &mut Context<Self>) -> AnyElement {
        #[cfg(test)]
        gpui::frame_stats::count("tab strip renders");
        let theme = *theme(cx);
        let theme = &theme;
        let compact = self.parts.inputs.title_above;
        let show_tabs = self.parts.inputs.show_tabs;
        let tabs = self.strip_tabs();
        let active = self.decks.active_id();
        let statuses = self.tab_statuses();
        let specs = tabs
            .iter()
            .map(|tab| {
                let preview = self.decks.preview_file_id(&tab.id).is_some();
                let dirty = tab
                    .editor_panes
                    .iter()
                    .flat_map(|pane| &pane.files)
                    .any(|file| self.file_dirty(&file.id, cx));
                let shown = active == Some(tab.id.as_str());
                let session = statuses.session(&tab.content_id, shown);
                let archived = session
                    .as_ref()
                    .filter(|(row, _)| row.archived)
                    .map(|(row, _)| title_tabs::archived_tip(row, &self.clock));
                let session = session.as_ref().map(|(row, activity)| (row, *activity));
                let mut spec = title_tabs::spec(tab, session, dirty, shown, preview, true, theme);
                if session.is_none()
                    && let Some(saved) = self.saved_tabs.get(&tab.content_id)
                {
                    spec = title_tabs::with_saved_title(spec, tab, saved, dirty);
                }
                let (env, _) = crate::scope::unscoped(&tab.content_id);
                let badge =
                    self.machine_badge(env.as_deref(), format!("tab-{}-machine", tab.id), cx);
                let archived = archived.map(|tip| title_tabs::archive_mark(&tab.id, tip, theme));
                if badge.is_some() || archived.is_some() {
                    spec.trailing_with_focus(move |focus| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .children(badge.map(|badge| badge.focused(focus)))
                            .children(archived)
                            .into_any_element()
                    })
                } else {
                    spec
                }
            })
            .collect();
        let workspace = cx.entity().downgrade();
        let select = {
            let workspace = workspace.clone();
            move |key: &SharedString, window: &mut Window, cx: &mut gpui::App| {
                let _ = workspace.update(cx, |workspace, cx| workspace.select_tab(key, window, cx));
            }
        };
        let close = {
            let workspace = workspace.clone();
            move |key: &SharedString, window: &mut Window, cx: &mut gpui::App| {
                let _ = workspace.update(cx, |workspace, cx| workspace.close_tab(key, window, cx));
            }
        };
        let pin = {
            let workspace = workspace.clone();
            move |key: &SharedString, _: &mut Window, cx: &mut gpui::App| {
                let _ = workspace.update(cx, |workspace, cx| workspace.pin_tab(key, cx));
            }
        };
        let reorder = {
            let workspace = workspace.clone();
            move |keys: Vec<SharedString>, _: &SharedString, _: &mut Window, cx: &mut gpui::App| {
                let _ = workspace.update(cx, |workspace, cx| workspace.reorder_tabs(&keys, cx));
            }
        };
        let context =
            move |key: &SharedString, at: Point<Pixels>, _: &mut Window, cx: &mut gpui::App| {
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.load_tab_fallback_models(key.as_str(), cx);
                    workspace.tab_menu = Some((key.to_string(), at));
                    cx.notify();
                });
            };
        div()
            .flex()
            .flex_none()
            .items_stretch()
            .h(px(nav::HEADER_HEIGHT))
            .border_b_1()
            .border_color(theme.stroke_separator)
            .when(compact, |strip| {
                strip
                    .when(crate::settings::appearance::opaque_body(cx), |strip| {
                        strip.bg(theme.bg)
                    })
                    .child(nav::compact_title_nav(
                        self.can_rail_back(),
                        self.can_rail_forward(),
                        cx,
                    ))
            })
            .children(self.projectless_picker(cx))
            .children(
                (!self.sessions_in_rail(cx)
                    && !self.layout.sessions_open
                    && self.tree_root(cx).is_some_and(|root| {
                        minicode_display::paths::looks_like_project(&host_path(&root).1)
                    }))
                .then(|| {
                    div().flex().items_center().px(px(6.)).child(
                        minicode_ui::IconButton::new(
                            "reopen-session-sidebar",
                            HugeIcon::DashboardSquare,
                            px(14.),
                            crate::shortcuts::with_shortcut(
                                "Toggle Session Sidebar",
                                "App: Toggle Session Sidebar",
                                cx,
                            ),
                        )
                        .size(minicode_ui::IconButtonSize::Small)
                        .on_click(
                            cx.listener(|workspace, _, _, cx| workspace.toggle_session_sidebar(cx)),
                        ),
                    )
                }),
            )
            .when(!show_tabs, |strip| {
                strip.child(
                    div()
                        .id("title-drag-area")
                        .debug_selector(|| "title-drag-area".to_owned())
                        .flex_1()
                        .h_full()
                        .titlebar_drag(),
                )
            })
            .children(show_tabs.then(|| {
                TabStrip::new(
                    "title-tabs",
                    "Workspace tabs",
                    specs,
                    active.map(|id| SharedString::from(id.to_owned())),
                    TabLook::minicode(theme),
                )
                .slot_role(Role::Button)
                .overflow_buttons()
                .on_empty_mouse_down(crate::window::titlebar_mouse_down)
                .on_select(select)
                .on_close(close)
                .on_pin(pin)
                .on_reorder(reorder)
                .on_context_menu(context)
            }))
            .children(self.strip_end(cx))
            .into_any_element()
    }

    pub(super) fn tab_file_entries(&self, target: &str, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let Some(file) = self
            .decks
            .tab(target)
            .and_then(focused_file_tab)
            .filter(|file| is_filesystem_tab(file) && !is_changes_tab(file))
        else {
            return Vec::new();
        };
        let workspace = cx.entity().downgrade();
        crate::files::file_actions::file_tab_entries(
            &file.path,
            &file.cwd,
            std::rc::Rc::new(move |failure, _, cx| {
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.tab_menu = None;
                    if let Some(failure) = failure {
                        workspace.show_file_action_failure(*failure, cx);
                    }
                    cx.notify();
                });
            }),
        )
    }

    pub(super) fn render_tab_menu(&self, cx: &mut Context<Self>) -> Option<ActionMenu> {
        let (target, at) = self.tab_menu.clone()?;
        let tabs = self.strip_tabs();
        let workspace = cx.entity().downgrade();
        let item = |label: &'static str, action: &'static str, glyph: HugeIcon| {
            let workspace = workspace.clone();
            let target = target.clone();
            let ids = title_tabs::context_close_ids(&tabs, &target, action);
            let empty = ids.is_empty();
            MenuItem::new(label, move |window, cx| {
                let ids = ids.clone();
                let target = target.clone();
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.tab_menu = None;
                    if action == "close" {
                        workspace.close_tab(&target, window, cx);
                    } else {
                        workspace.close_tabs(ids, window, cx);
                    }
                });
            })
            .icon(glyph)
            .disabled(action != "close" && empty)
        };
        let close = {
            let workspace = workspace.clone();
            move |_: minicode_ui::popover::Dismiss, _: &mut Window, cx: &mut gpui::App| {
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.tab_menu = None;
                    cx.notify();
                });
            }
        };
        Some(
            ActionMenu::new("title-tab-menu", Anchor::Point(at), "Tab actions", close)
                .explorer()
                .above_notices()
                .width(TAB_MENU_WIDTH)
                .align(Align::Start)
                .entries(self.tab_file_entries(&target, cx))
                .entries(self.tab_fallback_menu(&target, cx))
                .entry(item("Close Tab", "close", HugeIcon::X))
                .entry(MenuEntry::Separator)
                .entry(item("Close Other Tabs", "others", HugeIcon::CircleX))
                .entry(item(
                    "Close Tabs to the Right",
                    "right",
                    HugeIcon::PanelRight,
                ))
                .entry(item("Close Tabs to the Left", "left", HugeIcon::PanelLeft)),
        )
    }

    pub(super) fn render_rail_item(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        #[cfg(test)]
        gpui::frame_stats::count("rail rows rendered");
        let theme = *theme(cx);
        let active = self.parts.inputs.open_row.clone();
        match self.rail_items.get(index) {
            Some(item) => {
                let item = item.clone();
                let renaming = self
                    .renaming
                    .as_ref()
                    .and_then(|renaming| match &item.item {
                        Item::Header {
                            kind:
                                rail::SectionKind::Folder {
                                    project, folder_id, ..
                                },
                            ..
                        } if *project == renaming.place && *folder_id == renaming.folder_id => {
                            Some(renaming.field.clone())
                        }
                        _ => None,
                    })
                    .or_else(|| self.session_rename_field(&item.item));
                let row = rail::render_item(
                    self,
                    &item,
                    rail::RowState {
                        active: active.as_deref(),
                        picked: &self.picks.selected,
                        renaming,
                        drag: self.row_drag(&item, cx),
                        linked_update: matches!(&item.item, Item::Session(card) if self.linked_update_shown(&card.id, cx)),
                        dimmed: self.item_unreachable(&item.item),
                    },
                    &theme,
                    window,
                    cx,
                );
                let id = rail::selector(&item.key);
                let row = if self.rail_motion.lifted(&id) {
                    rail::gliding(row, item.piece, &theme)
                } else {
                    row
                };
                self.rail_motion.row(id, row)
            }
            None => div().into_any_element(),
        }
    }

    pub fn open_id(&mut self, session_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let row = self
            .sessions
            .rows()
            .find(|row| row.id == session_id)
            .cloned();
        if let Some(row) = row {
            self.open(&row, window, cx);
        }
    }

    pub(crate) fn report(&mut self, problem: String) {
        if !self.problems.contains(&problem) {
            self.problems.push(problem);
        }
    }

    pub(super) fn tab_sessions(&self) -> Vec<TabSession> {
        snapshot::tab_sessions(&self.sessions.rows().collect::<Vec<_>>())
    }

    pub fn open_files(&self, cx: &gpui::App) -> Vec<FilePaneTab> {
        let mut files = files_in_workspace_tabs(self.decks.tabs())
            .into_iter()
            .cloned()
            .collect::<Vec<_>>();
        files.extend(self.terminals.read(cx).open_files());
        files
    }

    pub fn terminals(&self) -> &Entity<Terminals> {
        &self.terminals
    }

    pub(super) fn terminal_project(&self, cx: &gpui::App) -> Option<TerminalProject> {
        let path = self
            .tree_root(cx)
            .or_else(|| {
                self.new_session_draft()
                    .map(|draft| draft.read(cx).cwd().to_owned())
            })
            .unwrap_or_else(|| "~".to_owned());
        let env = host_path(&path).0;
        let machine = self.machine_of(env.as_deref())?;
        let connected = matches!(machine.status(cx), Some(MachineStatus::Open { .. }));
        Some(TerminalProject {
            path,
            env,
            machine,
            connected,
        })
    }

    pub(super) fn sync_terminals(&mut self, cx: &mut Context<Self>) {
        let project = self.terminal_project(cx);
        self.terminals
            .update(cx, |terminals, cx| terminals.set_project(project, cx));
    }

    pub(super) fn terminal_cwd(&self, cx: &gpui::App) -> String {
        let file = self.decks.active_file().map(|file| file.cwd.as_str());
        let row = self
            .decks
            .active_session()
            .and_then(|row_id| self.sessions.rows().find(|row| row.id == row_id));
        let live = row
            .and_then(|row| self.views.get(&row.id))
            .and_then(|(view, _)| view.read(cx).live().value());
        let worktree = row.zip(live).and_then(|(row, host)| {
            host.session
                .worktree_cwd
                .as_deref()
                .map(|path| Scope::of(&row.id).path(path))
        });
        let session = row.map(|row| TerminalCwdSession {
            cwd: &row.cwd,
            worktree_cwd: worktree.as_deref(),
            worktree_removed: live.is_some_and(|host| host.session.worktree_removed),
        });
        let fallback = self
            .terminal_project(cx)
            .map(|project| project.path)
            .unwrap_or_default();
        new_terminal_cwd(file, session.as_ref(), &fallback).to_owned()
    }

    pub fn open_terminal(
        &mut self,
        cwd: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cwd = cwd.map_or_else(|| self.terminal_cwd(cx), str::to_owned);
        self.terminals.update(cx, |terminals, cx| {
            terminals.open_terminal(&cwd, window, cx)
        });
    }

    pub fn toggle_terminals(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cwd = self.terminal_cwd(cx);
        self.terminals
            .update(cx, |terminals, cx| terminals.toggle(&cwd, window, cx));
    }
}

pub(super) fn pane() -> gpui::StyleRefinement {
    gpui::StyleRefinement::default().size_full().min_w_0()
}
