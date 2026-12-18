use super::*;

impl ChangesPanel {
    fn set_status(&mut self, text: &str, cx: &mut Context<Self>) {
        self.status = Some(text.into());
        self.status_clear = Some(cx.spawn(async move |panel, cx| {
            cx.background_executor().timer(STATUS_CLEAR).await;
            let _ = panel.update(cx, |panel, cx| {
                panel.status = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn mutated(&mut self, rewritten: Rewritten, cx: &mut Context<Self>) {
        self.reload(cx);
        cx.emit(ChangesEvent::Mutated(rewritten));
    }

    fn alert(error: String, window: &mut Window, cx: &mut App) {
        drop(window.prompt(PromptLevel::Critical, &error, None, &["OK"], cx));
    }

    async fn confirmed(
        panel: &WeakEntity<Self>,
        question: Question,
        cx: &mut AsyncWindowContext,
    ) -> bool {
        let Ok(answer) = panel.update_in(cx, |_, window, cx| {
            window.prompt(
                PromptLevel::Warning,
                &question.message,
                None,
                &[question.ok, "Cancel"],
                cx,
            )
        }) else {
            return false;
        };
        matches!(answer.await, Ok(0))
    }

    fn run_planned(&mut self, planned: Planned, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let machine = self.machine.clone();
        let cwd = self.cwd.clone();
        cx.spawn_in(window, async move |panel, cx| {
            if let Some(question) = planned.ask.clone()
                && !Self::confirmed(&panel, question, cx).await
            {
                return;
            }
            let started = panel.update(cx, |panel, cx| {
                if panel.busy.is_some() {
                    return false;
                }
                panel.busy = Some(planned.busy.clone());
                cx.notify();
                true
            });
            if !matches!(started, Ok(true)) {
                return;
            }
            let result = run_call(&machine, &cwd, &planned.call, cx).await;
            if let Err(error) = result {
                let _ = panel.update_in(cx, |panel, window, cx| {
                    panel.busy = None;
                    Self::alert(error.to_string(), window, cx);
                    cx.notify();
                });
                return;
            }
            let Ok(read) = panel.update(cx, |_, cx| {
                machine.request::<minicode_connection::minicode_protocol::git::GitDiffIndexMethod>(
                    minicode_connection::minicode_protocol::git::GitDiffIndexParams {
                        cwd: cwd.clone(),
                        sync: None,
                    },
                    cx,
                )
            }) else {
                return;
            };
            let result = read.await;
            let _ = panel.update_in(cx, |panel, window, cx| {
                panel.busy = None;
                match result {
                    Ok(index) => {
                        let source = super::super::resource::index(&machine, &cwd, cx);
                        source.update(cx, |source, cx| source.seed(index.clone(), cx));
                        panel.index_changed(index, cx);
                        cx.emit(ChangesEvent::Mutated(planned.rewritten.clone()));
                    }
                    Err(error) => {
                        Self::alert(format!("Refreshing changes failed: {error}"), window, cx);
                        panel.mutated(planned.rewritten.clone(), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn run_file(
        &mut self,
        file: usize,
        action: FileAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.index.as_ref().and_then(|index| index.files.get(file)) else {
            return;
        };
        let planned = plan_file(file, action);
        self.run_planned(planned, window, cx);
    }

    pub(super) fn run_all(
        &mut self,
        action: FileAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = &self.index else {
            return;
        };
        let unstaged: Vec<GitChangedFile> = index
            .files
            .iter()
            .filter(|file| file.unstaged)
            .cloned()
            .collect();
        if let Some(planned) = plan_all(action, &unstaged, index.unstaged_total) {
            self.run_planned(planned, window, cx);
        }
    }

    pub(super) fn pull(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.gate(cx).can_pull() || self.busy.is_some() {
            return;
        }
        self.status = None;
        self.busy = Some("pull".into());
        self.menu = None;
        cx.notify();
        let request = self.machine.request::<GitPullMethod>(
            GitCwdParams {
                cwd: self.cwd.clone(),
            },
            cx,
        );
        cx.spawn_in(window, async move |panel, cx| {
            let result = request.await;
            let _ = panel.update_in(cx, |panel, window, cx| {
                panel.busy = None;
                match result {
                    Ok(_) => {
                        panel.mutated(Rewritten::All, cx);
                        panel.set_status(PULL_DONE, cx);
                    }
                    Err(error) => Self::alert(error.to_string(), window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.generating.is_some() {
            self.cancel_generation(cx);
            if self.busy.as_deref() == Some("generate") {
                self.busy = None;
            }
            cx.notify();
            return;
        }
        if !self.gate(cx).can_generate() {
            return;
        }
        self.busy = Some("generate".into());
        let machine = self.machine.clone();
        let cwd = self.cwd.clone();
        let harness = self.harness;
        let ticket = Rc::new(TextRunTicket::default());
        let running = ticket.clone();
        let task = cx.spawn_in(window, async move |panel, cx| {
            let result =
                super::super::commit_message::generate(machine, harness, cwd, running.clone(), cx)
                    .await;
            let _ = panel.update_in(cx, |panel, window, cx| {
                if !panel
                    .generating
                    .as_ref()
                    .is_some_and(|(_, current)| Rc::ptr_eq(current, &running))
                {
                    return;
                }
                panel.generating = None;
                if panel.busy.as_deref() == Some("generate") {
                    panel.busy = None;
                }
                match result {
                    Ok(message) => panel
                        .message
                        .update(cx, |field, cx| field.set_text(message, cx)),
                    Err(error) => Self::alert(error, window, cx),
                }
                cx.notify();
            });
        });
        self.generating = Some((task, ticket));
        cx.notify();
    }

    pub(super) fn cancel_generation(&mut self, cx: &mut gpui::App) {
        let Some((task, ticket)) = self.generating.take() else {
            return;
        };
        ticket.cancel(&self.machine, cx);
        if !ticket.admitted() {
            task.detach();
        }
    }

    pub(super) fn toggle_amend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        if self.amend.take().is_some() {
            self.update_placeholder(cx);
            cx.notify();
            return;
        }
        let request = self.machine.request::<GitHeadMessageMethod>(
            GitCwdParams {
                cwd: self.cwd.clone(),
            },
            cx,
        );
        cx.spawn_in(window, async move |panel, cx| {
            let result = request.await;
            let _ = panel.update_in(cx, |panel, window, cx| match result {
                Ok(head) => {
                    if panel.message.read(cx).text().trim().is_empty() {
                        panel
                            .message
                            .update(cx, |field, cx| field.set_text(head.message, cx));
                    }
                    panel.amend = Some((
                        panel.index.as_ref().and_then(|index| index.branch.clone()),
                        panel.index.as_ref().and_then(|index| index.head.clone()),
                    ));
                    panel.update_placeholder(cx);
                    cx.notify();
                }
                Err(error) => Self::alert(error.to_string(), window, cx),
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn commit(
        &mut self,
        push: bool,
        create_pr: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let gate = self.gate(cx);
        if !gate.can_commit() {
            return;
        }
        let questions: Vec<Question> = [
            gate.default_branch_question(create_pr)
                .filter(|_| push || create_pr),
            gate.amend_question(),
        ]
        .into_iter()
        .flatten()
        .collect();
        let message = self.message.read(cx).text().to_owned();
        let amend = self.amend.is_some();
        let machine = self.machine.clone();
        let cwd = self.cwd.clone();
        cx.spawn_in(window, async move |panel, cx| {
            for question in questions {
                if !Self::confirmed(&panel, question, cx).await {
                    return;
                }
            }
            let started = panel.update(cx, |panel, cx| {
                if panel.busy.is_some() {
                    return false;
                }
                panel.busy = Some(if create_pr { "pr" } else { "commit" }.into());
                panel.menu = None;
                cx.notify();
                true
            });
            if !matches!(started, Ok(true)) {
                return;
            }
            let result = async {
                cx.update(|_, cx| {
                    machine.request::<GitCommitMethod>(
                        GitCommitMessageParams {
                            cwd: cwd.clone(),
                            message,
                            amend,
                        },
                        cx,
                    )
                })
                .map_err(|error| error.to_string())?
                .await
                .map_err(|error| error.to_string())?;
                if push || create_pr {
                    cx.update(|_, cx| {
                        machine.request::<GitPushMethod>(GitCwdParams { cwd: cwd.clone() }, cx)
                    })
                    .map_err(|error| error.to_string())?
                    .await
                    .map_err(|error| error.to_string())?;
                }
                let _ = panel.update(cx, |panel, cx| {
                    if push || create_pr {
                        panel.pr_activity(None, cx);
                    }
                    panel.message.update(cx, |field, cx| field.set_text("", cx));
                    panel.amend = None;
                    panel.update_placeholder(cx);
                    panel.mutated(Rewritten::Nothing, cx);
                });
                if create_pr {
                    Self::open_created_pr(&panel, cx).await?;
                }
                Ok::<(), String>(())
            }
            .await;
            let _ = panel.update_in(cx, |panel, window, cx| {
                panel.busy = None;
                if let Err(error) = result {
                    Self::alert(error, window, cx);
                    panel.mutated(Rewritten::Nothing, cx);
                }
                if create_pr {
                    panel.load_pr(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    async fn open_created_pr(
        panel: &WeakEntity<Self>,
        cx: &mut AsyncWindowContext,
    ) -> Result<(), String> {
        let (machine, cwd, remote, harness) = panel
            .read_with(cx, |panel, _| {
                (
                    panel.machine.clone(),
                    panel.cwd.clone(),
                    panel.remote,
                    panel.harness,
                )
            })
            .map_err(|error| error.to_string())?;
        let range = cx
            .update(|_, cx| {
                machine.request::<GitRangeContextMethod>(GitCwdParams { cwd: cwd.clone() }, cx)
            })
            .map_err(|error| error.to_string())?
            .await
            .map_err(|error| error.to_string())?;
        let draft: PrDraft = if remote {
            remote_pr_draft(&range)
        } else {
            let reply = run_text(
                machine.clone(),
                harness,
                cwd.clone(),
                "pr",
                pr_prompt(&range),
                Rc::new(TextRunTicket::default()),
                cx,
            )
            .await
            .ok();
            generated_pr_draft(&range, reply.as_deref())
        };
        if draft.title.is_empty() {
            return Err(NO_PR_CONTENT.into());
        }
        let created = cx
            .update(|_, cx| {
                machine.request::<GitPrCreateMethod>(
                    GitPrCreateParams {
                        cwd: cwd.clone(),
                        title: draft.title,
                        body: draft.body,
                        base: draft.base,
                        head: draft.head,
                    },
                    cx,
                )
            })
            .map_err(|error| error.to_string())?
            .await
            .map_err(|error| error.to_string())?;
        if let Some(number) = created_pr_number(&created.url) {
            let _ = panel.update(cx, |panel, cx| panel.pr_activity(Some(number), cx));
        }
        cx.update(|_, cx| cx.open_url(created.url.trim()))
            .map_err(|error| error.to_string())
    }

    fn pr_activity(&self, number: Option<u64>, cx: &mut Context<Self>) {
        if let Some(number) = number.or(self.pr.as_ref().map(|pr| pr.number)) {
            cx.emit(ChangesEvent::PrActivity {
                number,
                cwd: self.cwd.clone(),
            });
        }
    }

    pub(super) fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let gate = self.gate(cx);
        if self.index.is_none() || !(gate.can_sync() || gate.can_publish()) || self.busy.is_some() {
            return;
        }
        let pushes_commits = self
            .index
            .as_ref()
            .is_some_and(|index| index.sync.ahead > 0);
        self.busy = Some("sync".into());
        cx.notify();
        let request = self.machine.request::<GitSyncMethod>(
            GitCwdParams {
                cwd: self.cwd.clone(),
            },
            cx,
        );
        cx.spawn_in(window, async move |panel, cx| {
            let result = request.await;
            let _ = panel.update_in(cx, |panel, window, cx| {
                panel.busy = None;
                match result {
                    Err(error) => Self::alert(error.to_string(), window, cx),
                    Ok(_) if pushes_commits => panel.pr_activity(None, cx),
                    Ok(_) => {}
                }
                panel.mutated(Rewritten::All, cx);
                panel.load_pr(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn create_pr(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let gate = self.gate(cx);
        if !gate.can_create_pr() || self.busy.is_some() {
            return;
        }
        let question = gate.default_branch_question(true);
        let ahead = self
            .index
            .as_ref()
            .is_some_and(|index| index.sync.ahead > 0);
        let machine = self.machine.clone();
        let cwd = self.cwd.clone();
        cx.spawn_in(window, async move |panel, cx| {
            if let Some(question) = question
                && !Self::confirmed(&panel, question, cx).await
            {
                return;
            }
            let started = panel.update(cx, |panel, cx| {
                if panel.busy.is_some() {
                    return false;
                }
                panel.busy = Some("pr".into());
                cx.notify();
                true
            });
            if !matches!(started, Ok(true)) {
                return;
            }
            let result = async {
                if ahead {
                    cx.update(|_, cx| {
                        machine.request::<GitPushMethod>(GitCwdParams { cwd: cwd.clone() }, cx)
                    })
                    .map_err(|error| error.to_string())?
                    .await
                    .map_err(|error| error.to_string())?;
                }
                Self::open_created_pr(&panel, cx).await
            }
            .await;
            let _ = panel.update_in(cx, |panel, window, cx| {
                panel.busy = None;
                if let Err(error) = result {
                    Self::alert(error, window, cx);
                }
                panel.mutated(Rewritten::Nothing, cx);
                panel.load_pr(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn toggle_menu(&mut self, kind: MenuKind, cx: &mut Context<Self>) {
        self.menu = if self.menu == Some(kind) {
            None
        } else {
            Some(kind)
        };
        cx.notify();
    }

    pub(crate) fn toggle_view(&mut self, cx: &mut Context<Self>) {
        self.view = self.view.toggled();
        self.remember(cx);
        cx.emit(ChangesEvent::ViewChanged(self.view));
        self.rebuild(cx);
    }

    fn remember(&self, cx: &mut Context<Self>) {
        cx.set_global(ChangesMemory {
            view: self.view,
            staged_open: self.staged_open,
            changes_open: self.changes_open,
            collapsed: self.collapsed.clone(),
        });
    }

    pub(super) fn toggle_section(&mut self, side: DiffSide, cx: &mut Context<Self>) {
        match side {
            DiffSide::Staged => self.staged_open = !self.staged_open,
            DiffSide::Unstaged => self.changes_open = !self.changes_open,
        }
        self.remember(cx);
        self.rebuild(cx);
    }

    pub(super) fn toggle_dir(&mut self, side: DiffSide, path: &str, cx: &mut Context<Self>) {
        let key = collapse_key(side, path);
        if !self.collapsed.remove(&key) {
            self.collapsed.insert(key);
        }
        self.remember(cx);
        self.rebuild(cx);
    }

    pub(super) fn open_file(
        &mut self,
        file: usize,
        side: DiffSide,
        pin: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.index.as_ref().and_then(|index| index.files.get(file)) else {
            return;
        };
        if file.status == GitFileStatus::Deleted {
            return;
        }
        cx.emit(ChangesEvent::OpenFile {
            path: file.path.clone(),
            side,
            pin,
        });
    }

    pub(super) fn hover_line(&mut self, line: usize, hovering: bool, cx: &mut Context<Self>) {
        let next = if hovering {
            Some(line)
        } else if self.hovered == Some(line) {
            None
        } else {
            self.hovered
        };
        if next != self.hovered {
            self.hovered = next;
            cx.notify();
        }
    }
}
