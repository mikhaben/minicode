use super::*;
use minicode_ui::type_scale::TypeScaled;
use minicode_ui::{InputLook, TextInput};

impl SearchDialog {
    pub fn new(live: Entity<Live>, cx: &mut Context<SearchDialog>) -> SearchDialog {
        let field = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_placeholder(PLACEHOLDER, cx);
            field.set_label(LABEL);
            field.set_search();
            field
        });
        cx.subscribe(&field, |dialog, field, event: &FieldEvent, cx| {
            if *event == FieldEvent::Changed {
                let query = field.read(cx).text().to_owned();
                dialog.set_query(query, cx);
            }
        })
        .detach();
        SearchDialog {
            live,
            field,
            query: String::new(),
            shown: None,
            opener: None,
            modal_focus: minicode_ui::modal::ModalFocus::new(cx),
            indexes: Vec::new(),
            found: HashMap::new(),
            searches: HashMap::new(),
            leave: None,
            _machines: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.shown
            .as_ref()
            .is_some_and(|shown| shown.phase == Phase::Entering)
    }

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<SearchDialog>) {
        if self.is_open() {
            return;
        }
        self.leave = None;
        self.opener = window.focused(cx);
        self.shown = Some(Shown {
            phase: Phase::Entering,
            since: cx.background_executor().now(),
        });
        self.query.clear();
        self.found.clear();
        self.searches.clear();
        self.field.update(cx, |field, cx| field.set_text("", cx));
        if let Some((machines, _)) = self.live.read(cx).machine() {
            self._machines =
                Some(cx.observe(&machines, |dialog, machines, cx| dialog.sync(&machines, cx)));
            self.sync(&machines, cx);
        }
        window.focus(&self.field.focus_handle(cx), cx);
        cx.notify();
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<SearchDialog>) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        if shown.phase == Phase::Leaving {
            return;
        }
        shown.phase = Phase::Leaving;
        shown.since = cx.background_executor().now();
        self._machines = None;
        self.searches.clear();
        if let Some(opener) = self.opener.take() {
            window.focus(&opener, cx);
        }
        let leave = modal::transition(Motion::Fade, cx);
        self.leave = Some(cx.spawn(async move |dialog, cx| {
            cx.background_executor().timer(leave).await;
            let _gone = dialog.update(cx, |dialog, cx| {
                dialog.shown = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn sync(&mut self, machines: &Entity<Machines>, cx: &mut Context<SearchDialog>) {
        let home = self.live.read(cx).machine().map(|(_, id)| id);
        let mut open: Vec<MachineId> = machines
            .read(cx)
            .machines()
            .map(|(id, _)| id.clone())
            .collect();
        open.sort_by_key(|id| (*id != MachineId::local(), id.0.clone()));
        self.indexes.retain(|index| open.contains(&index.id));
        self.found.retain(|id, _| open.contains(id));
        self.searches.retain(|id, _| open.contains(id));
        for id in &open {
            let online = matches!(
                machines.read(cx).status(id),
                Some(MachineStatus::Open { .. })
            );
            if let Some(index) = self.indexes.iter_mut().find(|index| index.id == *id) {
                index.online = online;
                if online && index._feed.is_none() {
                    let feed = self.listen(machines, id.clone(), cx);
                    let index = self
                        .indexes
                        .iter_mut()
                        .find(|index| index.id == *id)
                        .expect("retained index");
                    match feed {
                        Ok(feed) => index._feed = Some(feed),
                        Err(error) => index.catalog_error = Some(error),
                    }
                }
                continue;
            }
            let name = machine_name(id, home.as_ref(), cx);
            let (feed, catalog_error) = match self.listen(machines, id.clone(), cx) {
                Ok(feed) => (Some(feed), None),
                Err(error) => (None, Some(error)),
            };
            self.indexes.push(MachineIndex {
                id: id.clone(),
                online,
                name,
                projects: Vec::new(),
                loaded: false,
                catalog_error,
                _feed: feed,
            });
            if !self.query.trim().is_empty() {
                self.search(machines, id.clone(), cx);
            }
        }
        self.indexes.sort_by_key(|index| {
            open.iter()
                .position(|id| *id == index.id)
                .unwrap_or(usize::MAX)
        });
        cx.notify();
    }

    fn listen(
        &mut self,
        machines: &Entity<Machines>,
        id: MachineId,
        cx: &mut Context<SearchDialog>,
    ) -> Result<Task<()>, String> {
        let mut subscription = machines
            .read(cx)
            .subscribe::<ProjectsTopic>(&id, ProjectsTopicParams { app: None })
            .map_err(|error| error.to_string())?;
        let machines = machines.clone();
        Ok(cx.spawn(async move |dialog, cx| {
            while let Some(step) = subscription.next().await {
                let gone = dialog.update(cx, |dialog, cx| match step {
                    Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                        dialog.projects(&machines, &id, data, cx)
                    }
                    Ok(Step::End { reason, .. }) if reason.as_str() != "unsubscribed" => dialog
                        .catalog_failed(&id, end_text("Projects unavailable", reason.as_str()), cx),
                    Err(error) => dialog.catalog_failed(&id, error.to_string(), cx),
                    Ok(_) => {}
                });
                if gone.is_err() {
                    return;
                }
            }
        }))
    }

    fn catalog_failed(&mut self, id: &MachineId, error: String, cx: &mut Context<SearchDialog>) {
        if let Some(index) = self.indexes.iter_mut().find(|index| index.id == *id) {
            index.catalog_error = Some(error);
            cx.notify();
        }
    }

    fn projects(
        &mut self,
        machines: &Entity<Machines>,
        id: &MachineId,
        list: Vec<HostProject>,
        cx: &mut Context<SearchDialog>,
    ) {
        let Some(at) = self.indexes.iter().position(|index| index.id == *id) else {
            return;
        };
        let known: Vec<String> = self.indexes[at]
            .projects
            .iter()
            .map(|project| project.id.clone())
            .collect();
        let mut projects: Vec<ProjectRows> = std::mem::take(&mut self.indexes[at].projects);
        projects.retain(|project| list.iter().any(|listed| listed.id == project.id));
        for project in &list {
            if known.contains(&project.id) {
                continue;
            }
            let (feed, error) =
                match self.project_feed(machines, id.clone(), project.id.clone(), cx) {
                    Ok(feed) => (Some(feed), None),
                    Err(error) => (None, Some(error)),
                };
            projects.push(ProjectRows {
                id: project.id.clone(),
                rows: Vec::new(),
                fresh: false,
                error,
                feed,
            });
        }
        projects.sort_by_key(|project| {
            list.iter()
                .position(|listed| listed.id == project.id)
                .unwrap_or(usize::MAX)
        });
        let index = &mut self.indexes[at];
        index.projects = projects;
        index.catalog_error = None;
        index.loaded = true;
        cx.notify();
    }

    fn project_feed(
        &self,
        machines: &Entity<Machines>,
        id: MachineId,
        project_id: String,
        cx: &mut Context<SearchDialog>,
    ) -> Result<Task<()>, String> {
        let params = SessionsListParams {
            project_id: project_id.clone(),
            accept_unchanged: Some(false),
            filter: None,
            app: None,
            known: None,
        };
        let mut subscription = machines
            .read(cx)
            .subscribe::<SessionsListTopic>(&id, params)
            .map_err(|error| error.to_string())?;
        let machines = machines.clone();
        Ok(cx.spawn(async move |dialog, cx| {
            while let Some(step) = subscription.next().await {
                let gone = dialog.update(cx, |dialog, cx| {
                    let mut resubscribe = false;
                    dialog.with_project(&id, &project_id, cx, |project| match step {
                        Ok(Step::Snapshot {
                            data: SessionsListSnapshot::List(rows),
                            ..
                        }) => {
                            project.rows = rows;
                            project.fresh = true;
                            project.error = None;
                        }
                        Ok(Step::Event { data, .. }) => {
                            resubscribe = apply_session_list_event(&mut project.rows, data)
                                == ListApplied::Resubscribe;
                        }
                        Ok(Step::End { reason, .. }) if reason.as_str() != "unsubscribed" => {
                            project.fresh = false;
                            project.error =
                                Some(end_text("Session list unavailable", reason.as_str()));
                        }
                        Err(error) => project.error = Some(error.to_string()),
                        Ok(_) => {}
                    });
                    if resubscribe {
                        let feed =
                            dialog.project_feed(&machines, id.clone(), project_id.clone(), cx);
                        dialog.with_project(&id, &project_id, cx, |project| {
                            project.fresh = false;
                            match feed {
                                Ok(feed) => project.feed = Some(feed),
                                Err(error) => project.error = Some(error),
                            }
                        });
                    }
                });
                if gone.is_err() {
                    return;
                }
            }
        }))
    }

    fn with_project(
        &mut self,
        id: &MachineId,
        project_id: &str,
        cx: &mut Context<SearchDialog>,
        change: impl FnOnce(&mut ProjectRows),
    ) {
        let project = self
            .indexes
            .iter_mut()
            .find(|index| index.id == *id)
            .and_then(|index| {
                index
                    .projects
                    .iter_mut()
                    .find(|project| project.id == project_id)
            });
        if let Some(project) = project {
            change(project);
            cx.notify();
        }
    }

    pub(super) fn set_query(&mut self, query: String, cx: &mut Context<SearchDialog>) {
        if query == self.query {
            return;
        }
        self.query = query;
        self.searches.clear();
        let Some((machines, _)) = self.live.read(cx).machine() else {
            cx.notify();
            return;
        };
        let ids: Vec<MachineId> = self.indexes.iter().map(|index| index.id.clone()).collect();
        if !self.query.trim().is_empty() {
            for id in ids {
                self.search(&machines, id, cx);
            }
        }
        cx.notify();
    }

    fn search(
        &mut self,
        machines: &Entity<Machines>,
        id: MachineId,
        cx: &mut Context<SearchDialog>,
    ) {
        let query = self.query.trim().to_owned();
        let terms = message_search_terms(&query);
        let machines = machines.clone();
        let machine = id.clone();
        let task = cx.spawn(async move |dialog, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(SESSION_SEARCH_DEBOUNCE_MS))
                .await;
            let asked = dialog.update(cx, |_, cx| {
                terms
                    .iter()
                    .map(|(_, raw)| {
                        machines.read(cx).request::<SessionsSearch>(
                            &machine,
                            SessionSearchParams {
                                query: raw.clone(),
                                project_id: None,
                                include_archived: true,
                                limit: SEARCH_LIMIT,
                                app: None,
                            },
                            cx,
                        )
                    })
                    .collect::<Vec<_>>()
            });
            let Ok(asked) = asked else {
                return;
            };
            let answers = futures::future::join_all(asked).await;
            let found = answers
                .into_iter()
                .collect::<Result<Vec<SessionSearchResult>, _>>()
                .map(|results| merge_message_matches(&terms, &results));
            let _gone = dialog.update(cx, |dialog, cx| {
                let found = match found {
                    Ok(result) => Found {
                        query,
                        hits: result
                            .hits
                            .into_iter()
                            .map(|hit| (hit.session_id.clone(), hit))
                            .collect(),
                        truncated: result.truncated,
                        error: None,
                    },
                    Err(error) => Found {
                        query,
                        hits: HashMap::new(),
                        truncated: false,
                        error: Some(error.to_string()),
                    },
                };
                dialog.found.insert(machine, found);
                cx.notify();
            });
        });
        self.searches.insert(id, task);
    }

    pub(super) fn current(&self, id: &MachineId) -> Option<&Found> {
        let query = self.query.trim();
        self.found
            .get(id)
            .filter(|found| !query.is_empty() && found.query == query)
    }

    fn pick(
        &mut self,
        machine: MachineId,
        row: HostSessionSummary,
        window: &mut Window,
        cx: &mut Context<SearchDialog>,
    ) {
        let block_id = self
            .current(&machine)
            .and_then(|found| found.hits.get(&row.id))
            .and_then(|hit| hit.block_id.clone());
        self.close(window, cx);
        cx.emit(Picked {
            machine,
            row,
            block_id,
        });
    }

    fn section(
        &self,
        index: &MachineIndex,
        t: &MiniTokens,
        cx: &mut Context<SearchDialog>,
    ) -> AnyElement {
        let found = self.current(&index.id);
        let hits = found.map(|found| &found.hits);
        let rows = index.rows();
        let titles: Vec<SearchTitle> = rows
            .iter()
            .map(|row| SearchTitle::new(session_display_title(&row.title, &row.harness)))
            .collect();
        let ranked = rank_session_search(&rows, &titles, &self.query, |row| {
            hits.is_some_and(|hits| hits.contains_key(&row.id))
        });
        let searching = !self.query.trim().is_empty() && found.is_none();
        let error = if index.online {
            index.error()
        } else {
            Some("Machine offline. Showing retained conversations.")
        };
        let note = found.and_then(|found| match (&found.error, found.truncated) {
            (Some(error), _) => Some(format!("{UNAVAILABLE} {error}")),
            (None, true) => Some(SESSION_MESSAGE_SEARCH_LIMIT_NOTE.to_owned()),
            (None, false) => None,
        });
        let key = index.id.0.clone();
        let empty = index.loaded && error.is_none() && ranked.is_empty();
        let items: Vec<AnyElement> = ranked
            .iter()
            .map(|row| {
                let hit = hits.and_then(|hits| hits.get(&row.id));
                let fresh = index.fresh(&row.project_id);
                self.row(&index.id, row, hit, fresh, t, cx)
            })
            .collect();
        div()
            .id(SharedString::from(format!("search-machine-{key}")))
            .debug_selector({
                let key = key.clone();
                move || format!("search-machine-{key}")
            })
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(ROW_GAP))
            .child(
                div()
                    .mb(px(CAP_BOTTOM))
                    .px(px(CAP_X))
                    .text_color(t.ink3)
                    .text_step(CAP_SIZE)
                    .font_weight(FontWeight(600.))
                    .child(index.name.clone()),
            )
            .children(error.map(|error| {
                div()
                    .id(SharedString::from(format!("search-error-{key}")))
                    .debug_selector({
                        let key = key.clone();
                        move || format!("search-error-{key}")
                    })
                    .flex()
                    .items_center()
                    .py(px(ALERT_PAD))
                    .pr(px(ALERT_PAD))
                    .pl(px(ALERT_LEAD))
                    .rounded(t.r_lg)
                    .bg(t.surface)
                    .shadow(vec![card_ring(t)])
                    .text_color(t.attn)
                    .text_step(ALERT_SIZE)
                    .child(error.to_owned())
            }))
            .when(!index.loaded, |section| {
                let loading = format!("search-loading-{key}");
                section.child(
                    div()
                        .debug_selector(move || loading.clone())
                        .child(rows_skeleton(
                            t,
                            "search-loading",
                            LOADING.to_owned(),
                            LOADING_ROWS,
                        )),
                )
            })
            .when(empty, |section| {
                if searching {
                    section.child(note_line(t, &key, SEARCHING))
                } else {
                    section.child(empty_panel(
                        t,
                        &key,
                        if self.query.is_empty() {
                            NO_CONVERSATIONS
                        } else {
                            NOTHING_MATCHES
                        },
                    ))
                }
            })
            .children(items)
            .children(note.map(|note| note_line(t, &format!("{key}-note"), &note)))
            .into_any_element()
    }

    fn row(
        &self,
        machine: &MachineId,
        row: &HostSessionSummary,
        hit: Option<&SessionSearchHit>,
        fresh: bool,
        t: &MiniTokens,
        cx: &mut Context<SearchDialog>,
    ) -> AnyElement {
        let title = session_display_title(&row.title, &row.harness).to_owned();
        let view = agent_status(&AgentStatusFields::of_summary(row), None);
        let selector = format!("search-row-{}-{}", machine.0, row.id);
        let line = match hit {
            Some(hit) => snippet(t, &hit.preview, &self.query),
            None => status_line(t, row, &view, &selector),
        };
        let picked = (machine.clone(), row.clone());
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector({
                let selector = selector.clone();
                move || selector.clone()
            })
            .named(gpui::Role::Button, SharedString::from(title.clone()))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(ROW_INNER_GAP))
            .w_full()
            .min_h(px(ROW_HEIGHT))
            .my(px(ROW_MARGIN_Y))
            .p(px(ROW_PAD))
            .rounded(t.r_sm)
            .when(fresh, |item| {
                item.cursor_pointer()
                    .pressable(t)
                    .hover(|item| item.bg(t.raised))
                    .on_click(cx.listener(move |dialog, _, window, cx| {
                        let (machine, row) = picked.clone();
                        dialog.pick(machine, row, window, cx);
                    }))
            })
            .when(!fresh, |item| item.opacity(DISABLED))
            .child(
                div()
                    .flex_none()
                    .w(px(LEAD))
                    .flex()
                    .justify_center()
                    .child(mascot::task_face(session_tone(&row.id), px(FACE), t)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(ROW_GAP))
                    .child(
                        div()
                            .truncate()
                            .text_color(t.ink)
                            .text_step(TITLE_SIZE)
                            .font_weight(FontWeight(620.))
                            .child(title),
                    )
                    .child(line),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(STATUS_SLOT))
                    .flex()
                    .justify_center()
                    .child(activity::mark(
                        t,
                        view.tone,
                        view.work.live,
                        format!("{selector}-mark"),
                    )),
            )
            .into_any_element()
    }

    pub(super) fn sheet(
        &self,
        t: &MiniTokens,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<SearchDialog>,
    ) -> AnyElement {
        let sections: Vec<AnyElement> = self
            .indexes
            .iter()
            .map(|index| self.section(index, t, cx))
            .collect();
        let none = sections.is_empty();
        div()
            .id("search")
            .debug_selector(|| "search".to_owned())
            .w_full()
            .max_h(viewport.height * HEIGHT_SHARE)
            .flex()
            .flex_col()
            .p(px(PAD))
            .rounded(t.r_xl)
            .bg(t.overlay)
            .shadow(t.shadow_lg.clone())
            .text_color(t.ink)
            .font_family(t.font_ui)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                TextInput::new(
                    "search-input",
                    self.field.clone(),
                    InputLook {
                        gap: px(INPUT_GAP),
                        icon: px(ICON),
                        ..InputLook::minibot(t)
                            .height(px(INPUT_HEIGHT))
                            .padding_x(px(INPUT_PAD))
                            .radius(t.r_lg)
                            .text(INPUT_SIZE)
                    },
                )
                .icon(LucideIcon::Search)
                .trailing(
                    div()
                        .id("search-close")
                        .debug_selector(|| "search-close".to_owned())
                        .named(gpui::Role::Button, CLOSE)
                        .pressable(t)
                        .flex_none()
                        .size(px(CLOSE_SIZE))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .group("search-close")
                        .hover(|button| button.bg(t.sunk))
                        .cursor_pointer()
                        .child(
                            Icon::new(LucideIcon::X, px(ICON), t.ink2)
                                .group_hover_color("search-close", t.ink),
                        )
                        .on_click(cx.listener(|dialog, _, window, cx| dialog.close(window, cx))),
                ),
            )
            .child(
                div()
                    .id("search-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(LIST_GAP))
                    .pt(px(LIST_TOP))
                    .px(px(LIST_X))
                    .pb(px(LIST_BOTTOM))
                    .when(none, |list| {
                        list.child(
                            div()
                                .id("search-no-machines")
                                .debug_selector(|| "search-no-machines".to_owned())
                                .p(px(EMPTY_PAD))
                                .text_center()
                                .text_color(t.ink3)
                                .text_step(EMPTY_SIZE)
                                .child(NO_MACHINES),
                        )
                    })
                    .children(sections),
            )
            .into_any_element()
    }
}
