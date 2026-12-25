use super::*;

impl FileTree {
    pub(super) fn set_name_busy(&mut self, busy: bool, cx: &mut Context<Self>) {
        self.name_busy = busy;
        self.name
            .update(cx, |field, cx| field.set_disabled(busy, cx));
    }

    pub(super) fn reread(&mut self, path: String, cx: &mut Context<Self>) {
        self.reading.remove(&path);
        self.read_dir(path, cx);
    }

    pub(super) fn name_failed(&mut self, error: String, cx: &mut Context<Self>) {
        self.set_name_busy(false, cx);
        self.name_error = Some(error);
        self.rebuild(cx);
    }

    pub(super) fn after_op(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_name_busy(false, cx);
        window.focus(&self.focus, cx);
        self.read_git(cx);
        self.rebuild(cx);
    }

    pub(super) fn remap(&mut self, from: &str, to: &str) {
        self.expanded = self
            .expanded
            .iter()
            .map(|path| rebase_path(path, from, to))
            .collect();
        if let Some(selected) = &self.selected {
            self.selected = Some(rebase_path(selected, from, to));
        }
        if let Some(clip) = &mut self.clip
            && is_equal_or_inside(&clip.path, from)
        {
            clip.path = rebase_path(&clip.path, from, to);
        }
    }

    fn fail(&mut self, error: String, cx: &mut Context<Self>) {
        self.op_error = Some(error);
        self.rebuild(cx);
    }

    pub(super) fn delete(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        if path == self.cwd {
            return;
        }
        self.op_error = None;
        let is_dir = self.is_dir_at(&path);
        let label = basename(&path).to_owned();
        let question = if is_dir {
            format!("Delete folder “{label}” and everything inside it?")
        } else {
            format!("Delete “{label}”?")
        };
        let answer = window.prompt(PromptLevel::Warning, &question, None, &["OK", "Cancel"], cx);
        cx.spawn_in(window, async move |tree, cx| {
            if !matches!(answer.await, Ok(0)) {
                return;
            }
            let Ok(task) = tree.update(cx, |tree, cx| {
                tree.machine
                    .request::<FilesDelete>(FileParams { path: path.clone() }, cx)
            }) else {
                return;
            };
            let result = task.await;
            let _ = tree.update_in(cx, |tree, window, cx| match result {
                Ok(_) => {
                    let parent = parent_path(&path).to_owned();
                    if tree
                        .selected
                        .as_deref()
                        .is_some_and(|selected| is_equal_or_inside(selected, &path))
                    {
                        tree.selected = Some(parent.clone());
                    }
                    if tree
                        .clip
                        .as_ref()
                        .is_some_and(|clip| is_equal_or_inside(&clip.path, &path))
                    {
                        tree.clip = None;
                    }
                    if is_dir {
                        tree.forget(&path);
                    }
                    tree.reread(parent, cx);
                    cx.emit(TreeEvent::Deleted(path.clone()));
                    tree.after_op(window, cx);
                }
                Err(error) => tree.fail(problem(error), cx),
            });
        })
        .detach();
    }

    pub(super) fn paste(&mut self, at: String, window: &mut Window, cx: &mut Context<Self>) {
        self.op_error = None;
        let dest = self.create_parent(Some(&at));
        let Some(clip) = self.clip.clone() else {
            let copied = cx
                .read_from_clipboard()
                .map(|item| clipboard_file_paths(&item))
                .unwrap_or_default();
            self.copy_into(copied, dest, window, cx);
            return;
        };
        if clip.is_dir && is_equal_or_inside(&dest, &clip.path) {
            self.fail(PASTE_INTO_ITSELF.into(), cx);
            return;
        }
        let params = TransferParams {
            from: clip.path.clone(),
            dest_parent: dest.clone(),
        };
        let task = if clip.cut {
            self.machine.request::<FilesMove>(params, cx)
        } else {
            self.machine.request::<FilesCopy>(params, cx)
        };
        cx.spawn_in(window, async move |tree, cx| {
            let result = task.await;
            let _ = tree.update_in(cx, |tree, window, cx| match result {
                Ok(created) => {
                    if clip.cut {
                        if clip.is_dir {
                            tree.forget(&clip.path);
                        }
                        for dir in dirs_touched_by_move(&clip.path, &created.path) {
                            tree.reread(dir, cx);
                        }
                        tree.remap(&clip.path, &created.path);
                        cx.emit(TreeEvent::Moved {
                            from: clip.path.clone(),
                            to: created.path.clone(),
                        });
                        tree.clip = None;
                    } else {
                        tree.reread(dest.clone(), cx);
                    }
                    tree.expand(std::slice::from_ref(&dest), cx);
                    tree.selected = Some(created.path);
                    tree.after_op(window, cx);
                }
                Err(error) => tree.fail(problem(error), cx),
            });
        })
        .detach();
    }

    pub(super) fn copy_into(
        &mut self,
        paths: Vec<String>,
        dest: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() || !self.local {
            return;
        }
        self.op_error = None;
        let machine = self.machine.clone();
        cx.spawn_in(window, async move |tree, cx| {
            let mut created = None;
            let mut failed = None;
            for from in paths {
                let Ok(task) = tree.update(cx, |_, cx| {
                    machine.request::<FilesCopy>(
                        TransferParams {
                            from,
                            dest_parent: dest.clone(),
                        },
                        cx,
                    )
                }) else {
                    return;
                };
                match task.await {
                    Ok(path) => created = Some(path.path),
                    Err(error) => {
                        failed = Some(problem(error));
                        break;
                    }
                }
            }
            let _ = tree.update_in(cx, |tree, window, cx| {
                if created.is_some() || failed.is_none() {
                    tree.reread(dest.clone(), cx);
                    tree.expand(std::slice::from_ref(&dest), cx);
                }
                if let Some(created) = created {
                    tree.selected = Some(created);
                }
                match failed {
                    Some(error) => tree.fail(error, cx),
                    None => tree.after_op(window, cx),
                }
            });
        })
        .detach();
    }

    fn duplicate(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        if path == self.cwd {
            return;
        }
        let parent = parent_path(&path).to_owned();
        self.op_error = None;
        let task = self.machine.request::<FilesCopy>(
            TransferParams {
                from: path,
                dest_parent: parent.clone(),
            },
            cx,
        );
        cx.spawn_in(window, async move |tree, cx| {
            let result = task.await;
            let _ = tree.update_in(cx, |tree, window, cx| match result {
                Ok(created) => {
                    tree.reread(parent, cx);
                    tree.selected = Some(created.path);
                    tree.after_op(window, cx);
                }
                Err(error) => tree.fail(problem(error), cx),
            });
        })
        .detach();
    }

    pub(super) fn set_clip(
        &mut self,
        cut: bool,
        path: String,
        is_dir: bool,
        cx: &mut Context<Self>,
    ) {
        if path == self.cwd {
            return;
        }
        self.clip = Some(Clip { cut, path, is_dir });
        self.rebuild(cx);
    }

    pub(super) fn open_menu(&mut self, target: Target, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.naming = None;
        self.selected = Some(target.path.clone());
        self.menu = Some((target, at));
        self.rebuild(cx);
    }

    pub(super) fn run_action(
        &mut self,
        id: &str,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match id {
            "new-file" => self.start_create(false, Some(target.path), window, cx),
            "new-folder" => self.start_create(true, Some(target.path), window, cx),
            "cut" | "copy" if !target.root => {
                self.set_clip(id == "cut", target.path, target.is_dir, cx)
            }
            "paste" => self.paste(target.path, window, cx),
            "duplicate" => self.duplicate(target.path, window, cx),
            "copy-path" => cx.write_to_clipboard(ClipboardItem::new_string(target.path)),
            "copy-relative-path" => cx.write_to_clipboard(ClipboardItem::new_string(
                display_path(&target.path, Some(&self.cwd)).to_owned(),
            )),
            "rename" => self.start_rename(target.path, window, cx),
            "delete" => self.delete(target.path, window, cx),
            "open-browser" => {
                let tree = cx.entity().downgrade();
                let cwd = self.cwd.clone();
                dispatch_file_action(
                    FileAction::OpenDefaultBrowser,
                    &target.path,
                    Some(&cwd),
                    cx,
                    move |failure, cx| {
                        cx.defer(move |cx| {
                            let _ = tree.update(cx, |_, cx| {
                                cx.emit(TreeEvent::FileActionFailed(failure));
                            });
                        });
                    },
                );
            }
            "reveal" => cx.reveal_path(Path::new(&target.path)),
            "open-terminal" => {
                let cwd = if target.is_dir {
                    target.path
                } else {
                    parent_path(&target.path).to_owned()
                };
                cx.emit(TreeEvent::OpenTerminal(cwd));
            }
            _ => {}
        }
    }
}
